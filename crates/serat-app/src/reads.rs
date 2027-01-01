//! The index read commands, as a mapping and nothing else (FR-NAV-02, FR-NAV-04,
//! FR-STR-03, FR-BIN-02; ADR-0001, ADR-0010).
//!
//! Every statement, every limit and every ranking decision belongs to
//! `serat_index::Reader`; this module turns its values into the contract's and applies
//! rule 1: **no command waits for the index**. Anything but `Ready` answers
//! [`IndexRead::NotReady`] with the state, and a read that fails is reported the same
//! way (`Unavailable`), because the contract has no index error: a broken index is a
//! state, not a failed command.
//!
//! # The in-flight rule (task #47, #18b)
//!
//! `SearchArgs` documents at most one full-text search in flight per vault, with
//! `SearchOutcome::Superseded` for the interrupted one. The connection, its interrupt
//! handle and the outcome live in `serat-index`; [`SearchSlot`] holds the vault's one
//! `Arc<SearchConn>` and `search` reads through `Reader::with_search`. Backlinks and
//! property-only reads stay on a plain `Reader`. The match in [`map_outcome`] is
//! exhaustive with no `_` arm, so a new core outcome stops compiling here.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serat_core::{ScalarKind, TypeSpec, Violation};
use serat_extract::contract;
use serat_index::read::{HitKind, Reader, SearchConn};
use serat_index::{NoteCheck, TypeCheck as CoreTypeCheck, TypeList, index_path, read};

use crate::index::{HandleEpoch, index_dir_for};
use crate::ipc::{
    Backlink, BlockLocation, DeclaredKind, ExtractedLocation, HitLocation, IndexRead, IndexState,
    LinkResolution, Locator, NotLocalEntry, NotLocalList, NoteAnchors, NoteWarnings, RefusalReason,
    SearchHit, SearchOutcome, SwitcherCorpus, TreeEntryKind, TypeCheck, TypeDeclaration, TypeField,
    TypeRegistry, TypeWarning, UnreadNote, UnreadNotesList, UnreadReason,
};

/// A read-only connection to the index of the vault rooted at `root`.
///
/// Opened per call, deliberately: a rebuild replaces the database file, and a cached
/// connection would keep reading the old inode. Opening read-only is sub-millisecond
/// and the statements are prepared on first use. (The search connection is the one
/// exception, and is replaced by [`SearchSlot`] when the index handle changes.)
fn open_reader(root: &Path, search: Option<&SearchSlot>) -> Result<Reader, IndexRead<()>> {
    let path = index_path(&index_dir_for(root));
    let fail = |err: serat_core::IndexError| unavailable(&path, &err.to_string());
    let reader = Reader::open(&path).map_err(fail)?;
    match search {
        None => Ok(reader),
        Some(slot) => Ok(reader.with_search(slot.get(&path).map_err(fail)?)),
    }
}

/// The open vault's one search connection (architecture §4.5 obligation 2), created
/// once and shared by every search of that vault. It is created on the first search
/// that finds the index `Ready` (the file may not exist when the vault opens) and is
/// replaced when the app's [`HandleEpoch`] moves, that is when the index actor has
/// delivered a new handle because the database was rebuilt.
///
/// # Identity is the epoch, not the file
///
/// File metadata (inode, creation time) is not used: NTFS tunnelling gives a deleted
/// and recreated `index.db` the old creation time, so it cannot tell the two apart.
///
/// # One generation across reopens
///
/// The slot owns the generation counter and hands it to every connection it opens, so
/// a search on a new connection supersedes one still running on the old (§4.5: at most
/// one in flight), whichever connection each is on.
///
/// # Before a runtime rebuild: call [`SearchSlot::close`]
///
/// SQLite on Windows opens without delete sharing, so a held-open `index.db` makes the
/// rebuild's `remove_file` fail (reported as `InUse`). Any code that deletes or
/// replaces the index file while the vault is open **must** call `close()` first.
/// The one runtime rebuild, `AppState::rebuild_index`, calls [`SearchSlot::suspend`]
/// (which closes and then refuses to reopen) and [`SearchSlot::resume`] after it.
pub struct SearchSlot {
    pub(crate) epoch: HandleEpoch,
    pub(crate) generation: Arc<AtomicU64>,
    conn: Mutex<Option<(u64, Arc<SearchConn>)>>,
    /// Set while a runtime rebuild owns the file: [`SearchSlot::get`] refuses instead
    /// of reopening it. Read and written only under `conn`'s lock.
    suspended: std::sync::atomic::AtomicBool,
}

impl std::fmt::Debug for SearchSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchSlot").finish_non_exhaustive()
    }
}

impl SearchSlot {
    /// A slot keyed on `epoch`, which the index actor bumps for each new handle.
    #[must_use]
    pub fn new(epoch: HandleEpoch) -> Self {
        Self {
            epoch,
            generation: Arc::new(AtomicU64::new(0)),
            conn: Mutex::new(None),
            suspended: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// The vault's search connection for the index at `path`. The slot's lock is held
    /// only to clone or replace the `Arc`, never while a search runs.
    pub(crate) fn get(&self, path: &Path) -> Result<Arc<SearchConn>, serat_core::IndexError> {
        let mut slot = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        if self.suspended.load(Ordering::SeqCst) {
            return Err(serat_core::IndexError::InUse {
                message: "the index is being rebuilt".to_owned(),
            });
        }
        let epoch = self.epoch.load(Ordering::SeqCst);
        if let Some((have, conn)) = slot.as_ref()
            && *have == epoch
        {
            return Ok(Arc::clone(conn));
        }
        let conn = SearchConn::open_with_generation(path, Arc::clone(&self.generation))?;
        *slot = Some((epoch, Arc::clone(&conn)));
        Ok(conn)
    }

    /// Supersede any search in flight, drop the connection releasing the file, and keep
    /// it closed: until [`SearchSlot::resume`], a search is refused rather than
    /// reopening `index.db` (a runtime rebuild is about to delete it, and on Windows an
    /// open connection makes the delete fail). Serialised with [`SearchSlot::get`] by
    /// the slot's lock, so nothing reopens after this returns.
    ///
    /// **Required before any runtime rebuild deletes `index.db`** (Windows; see the
    /// type's documentation).
    pub fn suspend(&self) {
        let mut slot = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        self.suspended.store(true, Ordering::SeqCst);
        self.generation.fetch_add(1, Ordering::SeqCst);
        *slot = None;
    }

    /// Allow searches to open the (new) index again.
    pub fn resume(&self) {
        let _slot = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        self.suspended.store(false, Ordering::SeqCst);
    }

    /// Supersede any search in flight and drop the connection, releasing the file. A
    /// search still running returns `Superseded` at its next progress-handler call and
    /// then releases its `Arc`; the next search reopens.
    ///
    /// Prefer [`SearchSlot::suspend`] around a rebuild; this alone lets a search
    /// reopen the file straight away.
    pub fn close(&self) {
        let mut slot = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        self.generation.fetch_add(1, Ordering::SeqCst);
        *slot = None;
    }
}

fn unavailable(path: &Path, message: &str) -> IndexRead<()> {
    IndexRead::NotReady {
        state: IndexState::Unavailable {
            message: message.to_owned(),
            path: path.display().to_string(),
        },
    }
}

/// Run `read` against the index if (and only if) `state` is `Ready`.
pub fn read_when_ready<T>(
    state: IndexState,
    root: &Path,
    search: Option<&SearchSlot>,
    read: impl FnOnce(&Reader) -> Result<T, serat_core::IndexError>,
) -> IndexRead<T> {
    if !matches!(state, IndexState::Ready { .. }) {
        return IndexRead::NotReady { state };
    }
    let not_ready = |state: IndexState| IndexRead::NotReady { state };
    match open_reader(root, search) {
        Err(IndexRead::NotReady { state }) => not_ready(state),
        Err(IndexRead::Ready { .. }) => unreachable!("open_reader never reports Ready"),
        Ok(reader) => match read(&reader) {
            Ok(value) => IndexRead::Ready { value },
            Err(err) => {
                let path = index_path(&index_dir_for(root));
                not_ready(IndexState::Unavailable {
                    message: err.to_string(),
                    path: path.display().to_string(),
                })
            }
        },
    }
}

/// The index's page of unread notes in the contract's terms, with the same rule for a
/// path that is not a vault path.
pub fn map_unread_notes(page: serat_index::read::UnreadPage) -> UnreadNotesList {
    use serat_core::UnreadReason as Core;
    UnreadNotesList {
        total: page.total,
        entries: page
            .notes
            .into_iter()
            .filter(|note| serat_core::VaultPath::new(&note.path).is_ok())
            .map(|note| UnreadNote {
                path: note.path,
                reason: match note.reason {
                    Core::ParserFailed => UnreadReason::ParserFailed,
                    Core::NotUtf8 => UnreadReason::NotUtf8,
                    Core::NotReadable => UnreadReason::NotReadable,
                },
            })
            .collect(),
    }
}

/// The index's online-only page in the contract's terms. A row whose path is not a
/// vault path is left out: nothing may hand the webview one to send back.
pub fn map_not_local(page: serat_index::read::NotLocalPage) -> NotLocalList {
    NotLocalList {
        total: page.total,
        entries: page
            .files
            .into_iter()
            .filter(|file| serat_core::VaultPath::new(&file.path).is_ok())
            .map(|file| NotLocalEntry {
                path: file.path,
                size: file.size,
                kind: if file.asset {
                    TreeEntryKind::Asset
                } else {
                    TreeEntryKind::Note
                },
            })
            .collect(),
    }
}

/// The core's outcome in the contract's terms.
#[must_use]
///
/// `stat` answers for a vault-relative path (see [`StatResult`]). It is called for at most
/// [`STAT_HITS_PER_PAGE`] hits; see [`changed_since_indexed`].
pub fn map_outcome(
    outcome: read::SearchOutcome,
    stat: &dyn Fn(&str) -> StatResult,
) -> SearchOutcome {
    match outcome {
        read::SearchOutcome::Hits(hits) => SearchOutcome::Hits {
            items: hits
                .into_iter()
                .enumerate()
                .map(|(i, hit)| {
                    let changed = if i < STAT_HITS_PER_PAGE {
                        changed_since_indexed(&hit, stat)
                    } else {
                        None
                    };
                    map_hit(hit, changed)
                })
                .collect(),
        },
        read::SearchOutcome::NothingToSearch => SearchOutcome::NothingToSearch,
        read::SearchOutcome::TooManyPropertyTerms => SearchOutcome::TooManyPropertyTerms,
        read::SearchOutcome::UnbalancedQuote => SearchOutcome::UnbalancedQuote,
        read::SearchOutcome::Superseded => SearchOutcome::Superseded,
    }
}

/// What one stat of a hit's file came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatResult {
    /// `(mtime_ms, size)`.
    Got(i64, u64),
    /// The stat failed (gone, unreadable, escapes the vault): not what was indexed.
    Failed,
    /// Not attempted: the deadline passed or the search was superseded.
    Skipped,
}

/// The whole stat phase's budget (task #88): on a cold network share each stat can
/// cost ~10 ms, and the phase runs on the blocking thread after R1 has returned.
pub const STAT_DEADLINE: std::time::Duration = std::time::Duration::from_millis(50);

/// Wrap `stat` so that it stops at `deadline` from now, or once `superseded()` is true;
/// every hit after that is [`StatResult::Skipped`] and stays `None`.
pub fn budgeted_stat<'a>(
    deadline: std::time::Duration,
    superseded: impl Fn() -> bool + 'a,
    stat: impl Fn(&str) -> StatResult + 'a,
) -> impl Fn(&str) -> StatResult + 'a {
    let cutoff = std::time::Instant::now() + deadline;
    let stopped = std::cell::Cell::new(false);
    move |path| {
        if !stopped.get() && (std::time::Instant::now() >= cutoff || superseded()) {
            stopped.set(true);
        }
        if stopped.get() {
            StatResult::Skipped
        } else {
            stat(path)
        }
    }
}

/// The most hits per page that are stat-ed: R1's ceiling (architecture §4.5).
pub const STAT_HITS_PER_PAGE: usize = 50;

/// Whether a hit's file differs from what the index recorded, from one stat
/// (task #88, FR-NAV-02, US-05; the ruling in architecture §4.5).
///
/// `Some(mtime != row.mtime || size != row.size)`: the catch-up's own comparator, over
/// the same millisecond conversion as the walk (`Vault::stat`). A failed stat (the file
/// vanished, or cannot be read) is `Some(true)`: it is not what was indexed, which is the
/// honest answer to the hint (architecture §4.5). `None` only when the hit has no block
/// (a property-only hit is never stat-ed); the caller also leaves hits beyond
/// [`STAT_HITS_PER_PAGE`] at `None`.
///
/// **It is a hint, not a verdict.** A false positive: a `touch`, or a checkout that
/// rewrites identical bytes, moves the mtime and reads `Some(true)`. A false negative:
/// an edit that keeps both size and mtime (a same-size rewrite inside one coarse mtime
/// tick) reads `Some(false)`. Neither presents a wrong line as exact, because the
/// authority is the hash check at open, which compares `BlockLocation::note_hash` with
/// the bytes it reads. A binary is not hashed when it is opened, so for an asset
/// location this stat is the only check.
fn changed_since_indexed(hit: &read::SearchHit, stat: &dyn Fn(&str) -> StatResult) -> Option<bool> {
    hit.location.as_ref()?;
    let indexed = hit.indexed?;
    // The file the block is in: a sidecar hit is under its asset's path.
    let file = hit.sidecar_path.as_deref().unwrap_or(&hit.path);
    let (mtime_ms, size) = match stat(file) {
        StatResult::Got(mtime_ms, size) => (mtime_ms, size),
        StatResult::Failed => return Some(true),
        StatResult::Skipped => return None,
    };
    Some(mtime_ms != indexed.mtime_ms || i64::try_from(size).unwrap_or(i64::MAX) != indexed.size)
}

fn map_hit(hit: read::SearchHit, changed_since_indexed: Option<bool>) -> SearchHit {
    SearchHit {
        path: hit.path,
        title: hit.title,
        kind: map_kind(hit.kind),
        mime: hit.mime,
        sidecar_path: hit.sidecar_path,
        location: hit.location.map(map_location),
        snippet: hit.snippet.map(cut_snippet),
        changed_since_indexed,
    }
}

/// The most bytes of a snippet that cross IPC. FTS5 counts a snippet in tokens, and one
/// token of extracted text can be a whole 64 KiB block.
const SNIPPET_BYTES: usize = 1024;

/// How much of a cut snippet comes before its first match.
const SNIPPET_LEAD: usize = 256;

/// The most bytes of a heading path or a sheet name of a binary that cross IPC.
const NAME_BYTES: usize = 512;

/// What stands for the text a cut leaves out, as in `snippet()`'s own.
const ELLIPSIS: &str = "\u{2026}";

/// The longest prefix of `text` of at most `max` bytes, on a character boundary.
fn cut(mut text: String, max: usize) -> String {
    text.truncate(text.floor_char_boundary(max));
    text
}

/// The first match of a snippet: from the U+0002 that a U+0003 closes to just past that
/// U+0003. A mark of the text's own, with no partner, is passed over.
fn first_match(snippet: &str) -> Option<(usize, usize)> {
    let mut open = None;
    for (at, mark) in snippet.match_indices(['\u{2}', '\u{3}']) {
        if mark == "\u{2}" {
            open = Some(at);
        } else if let Some(open) = open {
            return Some((open, at + mark.len()));
        }
    }
    None
}

/// A snippet of at most [`SNIPPET_BYTES`], around its first match (U+0002 to U+0003): all
/// of the match, or its start if the match alone is too long. A highlight that the cut
/// would leave open is closed.
fn cut_snippet(snippet: String) -> String {
    if snippet.len() <= SNIPPET_BYTES {
        return snippet;
    }
    let (first, past) = first_match(&snippet).unwrap_or_else(|| {
        let at = snippet.find('\u{2}').unwrap_or(0);
        (at, at)
    });
    // Room for both ellipses and the closing delimiter.
    let room = SNIPPET_BYTES - 2 * ELLIPSIS.len() - 1;
    // Near the end the window moves back, so that it is still full. It moves forward for
    // a match that would not fit behind the lead, and never past the match's start.
    let from = first
        .saturating_sub(SNIPPET_LEAD)
        .min(snippet.len() - room)
        .max(past.saturating_sub(room))
        .min(first);
    // Rounded up: rounded down, the end would fall short of the match's.
    let start = snippet.ceil_char_boundary(from);
    let end = snippet.floor_char_boundary(start + room);
    let part = &snippet[start..end];
    let mut out = String::with_capacity(SNIPPET_BYTES);
    if start > 0 {
        out.push_str(ELLIPSIS);
    }
    out.push_str(part);
    // `rfind` gives `None` for no delimiter, which orders below any position.
    if part.rfind('\u{2}') > part.rfind('\u{3}') {
        out.push('\u{3}');
    }
    if end < snippet.len() {
        out.push_str(ELLIPSIS);
    }
    out
}

fn map_location(location: read::HitLocation) -> HitLocation {
    match location {
        read::HitLocation::Note(block) => HitLocation::Note(map_block(block)),
        read::HitLocation::Asset(block) => HitLocation::Asset(ExtractedLocation {
            block_id: block.block_id,
            heading_path: block.heading_path.map(|h| cut(h, NAME_BYTES)),
            locator: map_locator(block.block_id, &block.locator),
        }),
    }
}

/// `blocks.locator`, read by the one parser of its grammar. An unreadable one is a
/// defect: it is logged, and the hit is still shown.
fn map_locator(block_id: i64, text: &str) -> Option<Locator> {
    let Ok(locator) = text.parse::<contract::Locator>() else {
        // Not the text: a sheet's name is the document's.
        eprintln!("serat: block {block_id} has an unreadable locator");
        return None;
    };
    Some(match locator {
        contract::Locator::Page { page } => Locator::Page { page },
        contract::Locator::Slide { slide } => Locator::Slide { slide },
        contract::Locator::Section { section } => Locator::Section { section },
        contract::Locator::Cells { sheet, range } => Locator::Cells {
            sheet: sheet.map(|s| cut(s, NAME_BYTES)),
            range: range.to_string(),
        },
    })
}

fn map_kind(kind: HitKind) -> TreeEntryKind {
    match kind {
        HitKind::Note => TreeEntryKind::Note,
        HitKind::Asset => TreeEntryKind::Asset,
    }
}

fn map_block(block: read::BlockLocation) -> BlockLocation {
    BlockLocation {
        block_id: block.block_id,
        ord: block.ord,
        heading_path: block.heading_path,
        byte_start: block.byte_start,
        byte_end: block.byte_end,
        note_hash: block.note_hash,
        in_properties: block.in_properties.then_some(true),
    }
}

/// A backlink in the contract's terms.
#[must_use]
pub fn map_backlink(link: read::Backlink) -> Backlink {
    Backlink {
        source_path: link.source_path,
        source_title: link.source_title,
        block: link.block.map(map_block),
        excerpt: link.excerpt,
        frontmatter_keys: link.frontmatter_keys,
    }
}

/// The most targets one `resolve_links` call answers; the rest are not answered (the
/// contract says so). A viewport holds tens.
pub const MAX_LINK_TARGETS: usize = 1000;

/// A link target as written, split the way the editor splits it (`parseLinkInner` in
/// `app/src/editor/linkState.ts`): the note part, then a `#` subpath, or a `^` one when
/// there is no `#`. Never rewrites the text (C-01).
struct Written<'a> {
    note: &'a str,
    subpath: Option<Subpath<'a>>,
}

enum Subpath<'a> {
    /// `#Heading` or `#A#B#C`: the non-empty segments, outermost first. Each must be a
    /// heading under the previous one (task #184); a single segment matches anywhere.
    Heading(Vec<&'a str>),
    /// `#^id` or `^id`.
    Block(&'a str),
}

fn split_written(target: &str) -> Written<'_> {
    let target = target.trim();
    let hash = target.find('#');
    let caret = target.find('^');
    let Some(cut) = hash.or(caret) else {
        return Written {
            note: target,
            subpath: None,
        };
    };
    let note = target[..cut].trim();
    let rest = if hash.is_some() {
        &target[cut + 1..]
    } else {
        &target[cut..]
    };
    let subpath = match rest.strip_prefix('^') {
        Some(id) => Subpath::Block(id.trim()),
        None => {
            let mut segments: Vec<&str> =
                rest.split('#').filter(|s| !s.trim().is_empty()).collect();
            if segments.is_empty() {
                segments.push("");
            }
            Subpath::Heading(segments)
        }
    };
    Written {
        note,
        subpath: Some(subpath),
    }
}

/// `#A#B#C`: some heading matching `A`, then a heading matching `B` inside its section
/// (after it and before the next heading at its level or shallower, so deeper than it),
/// then `C` inside that one. Every candidate is tried, so `A` twice with `B` only under the
/// second still resolves. Text is compared folded and trimmed, as for a single segment.
fn heading_path_exists(anchors: &serat_index::read::Anchors, segments: &[&str]) -> bool {
    let folded: Vec<String> = anchors
        .headings
        .iter()
        .map(|h| serat_core::fold_case(h.text.trim()))
        .collect();
    let level = |i: usize| anchors.headings[i].level;
    let mut candidates: Vec<usize> = Vec::new();
    for (n, segment) in segments.iter().enumerate() {
        let want = serat_core::fold_case(segment.trim());
        let next: Vec<usize> = if n == 0 {
            (0..folded.len()).filter(|&j| folded[j] == want).collect()
        } else {
            let mut found = Vec::new();
            let mut seen = vec![false; folded.len()];
            for &i in &candidates {
                let outer = level(i);
                for (j, text) in folded.iter().enumerate().skip(i + 1) {
                    if level(j) <= outer {
                        break;
                    }
                    if *text == want && !seen[j] {
                        seen[j] = true;
                        found.push(j);
                    }
                }
            }
            found
        };
        if next.is_empty() {
            return false;
        }
        candidates = next;
    }
    true
}

fn subpath_exists(anchors: &serat_index::read::Anchors, subpath: &Subpath<'_>) -> bool {
    match subpath {
        Subpath::Heading(segments) => heading_path_exists(anchors, segments),
        Subpath::Block(id) => anchors.block_ids.iter().any(|b| b == id),
    }
}

/// `resolve_links` (FR-EDT-03, NFR-CMP-01): every target of the batch, answered, and then
/// every Markdown address written in `source` (task #459; FR-EDT-02, NFR-SEC-01). An
/// address is only compared with the paths the index or the tree has: nothing is opened,
/// and no answer names a place outside the vault.
///
/// `Ready` index: one R6 statement for the targets and one for the addresses, plus one R7 per distinct note
/// that a `#heading` or `^block` subpath must be checked in (`via: Index`). Anything
/// else, including an index that fails to open or read, answers from the tree's paths
/// (`via: Tree`, `subpath_found: None`: headings are not known yet), through the
/// resolver cached per tree generation (task #185: no fold per call). It never waits and
/// never errors; a write that has committed is seen by the next call because the reader
/// is opened per call (ADR-0020).
pub fn resolve_links(
    state: IndexState,
    root: &Path,
    source: &str,
    targets: &[String],
    addresses: &[String],
    tree_resolver: impl FnOnce() -> Arc<read::PathResolver>,
) -> Vec<LinkResolution> {
    let targets = &targets[..targets.len().min(MAX_LINK_TARGETS)];
    let addresses = &addresses[..addresses.len().min(MAX_LINK_TARGETS - targets.len())];
    let writtens: Vec<Written<'_>> = targets.iter().map(|t| split_written(t)).collect();
    let folded: Vec<String> = writtens
        .iter()
        .map(|w| serat_core::fold_case(if w.note.is_empty() { source } else { w.note }))
        .collect();
    if matches!(state, IndexState::Ready { .. })
        && let Ok(reader) = open_reader(root, None)
        && let Ok(paths) = reader.resolve_targets(&folded)
        && paths.len() == targets.len()
        && let Ok(found) = reader.resolve_addresses(source, addresses)
        && found.len() == addresses.len()
    {
        let mut anchors: std::collections::HashMap<String, Option<serat_index::read::Anchors>> =
            std::collections::HashMap::new();
        let mut out = Vec::with_capacity(targets.len() + addresses.len());
        for ((target, written), path) in targets.iter().zip(&writtens).zip(paths) {
            let subpath_found = match (&path, &written.subpath) {
                (Some(path), Some(subpath)) => {
                    let known = anchors
                        .entry(path.clone())
                        .or_insert_with(|| reader.note_anchors(path).ok().flatten());
                    known.as_ref().map(|a| subpath_exists(a, subpath))
                }
                _ => None,
            };
            out.push(LinkResolution {
                target: target.clone(),
                path,
                subpath_found,
                via: SwitcherCorpus::Index,
            });
        }
        out.extend(
            addresses
                .iter()
                .zip(found)
                .map(|(address, path)| LinkResolution {
                    target: address.clone(),
                    path,
                    subpath_found: None,
                    via: SwitcherCorpus::Index,
                }),
        );
        return out;
    }
    let resolver = tree_resolver();
    targets
        .iter()
        .zip(&folded)
        .map(|(target, folded)| LinkResolution {
            target: target.clone(),
            path: resolver.resolve(folded).map(str::to_owned),
            subpath_found: None,
            via: SwitcherCorpus::Tree,
        })
        .chain(addresses.iter().map(|address| LinkResolution {
            target: address.clone(),
            path: resolver.resolve_address(source, address).map(str::to_owned),
            subpath_found: None,
            via: SwitcherCorpus::Tree,
        }))
        .collect()
}

/// A note's anchors in the contract's terms.
#[must_use]
pub fn map_anchors(anchors: read::Anchors) -> NoteAnchors {
    NoteAnchors {
        headings: anchors.headings.into_iter().map(|h| h.text).collect(),
        block_ids: anchors.block_ids,
    }
}

/// The declarations in force in the contract's terms. The limit of the answer is applied
/// by `serat_index`, which also says whether it left a type out.
#[must_use]
pub fn map_type_registry(list: TypeList) -> TypeRegistry {
    TypeRegistry {
        types: list.types.into_iter().map(map_type).collect(),
        truncated: list.truncated,
    }
}

fn map_type(spec: TypeSpec) -> TypeDeclaration {
    TypeDeclaration {
        name: spec.name,
        fields: spec
            .fields
            .into_iter()
            .map(|field| TypeField {
                name: field.name,
                kind: map_declared(field.kind),
                list: field.list,
                required: field.required,
                values: field.values,
                default: field.default,
            })
            .collect(),
    }
}

fn map_declared(kind: ScalarKind) -> DeclaredKind {
    match kind {
        ScalarKind::Text => DeclaredKind::Text,
        ScalarKind::Number => DeclaredKind::Number,
        ScalarKind::Date => DeclaredKind::Date,
        ScalarKind::Boolean => DeclaredKind::Boolean,
    }
}

/// One note's check in the contract's terms. Every limit on it is `serat_index`'s.
#[must_use]
pub fn map_note_check(found: NoteCheck) -> NoteWarnings {
    NoteWarnings {
        indexed_hash: found.hash,
        type_name: found.type_name,
        check: match found.check {
            CoreTypeCheck::Undeclared => TypeCheck::Undeclared,
            CoreTypeCheck::Checked => TypeCheck::Checked,
            CoreTypeCheck::Updating => TypeCheck::Updating,
            CoreTypeCheck::TypeNote { problems } => TypeCheck::TypeNote { problems },
        },
        warnings: found.warnings.into_iter().map(map_violation).collect(),
        total: found.total,
    }
}

fn map_violation(violation: Violation) -> TypeWarning {
    match violation {
        Violation::NotCoercible {
            field,
            value,
            expected,
        } => TypeWarning::NotCoercible {
            field,
            value,
            expected: map_declared(expected),
        },
        Violation::Missing { field } => TypeWarning::Missing { field },
        Violation::Unreadable { field, reason } => TypeWarning::Unreadable {
            field,
            reason: match reason {
                serat_core::RefusalReason::Nested => RefusalReason::Nested,
                serat_core::RefusalReason::UnquotedLink => RefusalReason::UnquotedLink,
                serat_core::RefusalReason::BlockText => RefusalReason::BlockText,
                serat_core::RefusalReason::Continued => RefusalReason::Continued,
                serat_core::RefusalReason::Quote => RefusalReason::Quote,
                serat_core::RefusalReason::Syntax => RefusalReason::Syntax,
            },
        },
        Violation::NotInValues { field, value } => TypeWarning::NotInValues { field, value },
        Violation::SeveralValues { field, count } => TypeWarning::SeveralValues { field, count },
        Violation::TypeCase { written, declared } => TypeWarning::TypeCase { written, declared },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchors_of(headings: &[(u8, &str)]) -> serat_index::read::Anchors {
        serat_index::read::Anchors {
            headings: headings
                .iter()
                .map(|(level, text)| serat_index::read::Heading {
                    text: (*text).to_owned(),
                    level: *level,
                })
                .collect(),
            block_ids: Vec::new(),
        }
    }

    fn found(anchors: &serat_index::read::Anchors, target: &str) -> bool {
        let written = split_written(target);
        subpath_exists(anchors, &written.subpath.expect("a subpath"))
    }

    // Task #184 (FR-EDT-03, NFR-CMP-01, US-03): `#A#B` needs B inside A's section.
    #[test]
    fn a_nested_subpath_requires_each_segment_under_the_previous() {
        // # A / ## B / # C / ## B / ### D / ## E / # A / ## F / ### G
        let a = anchors_of(&[
            (1, "A"),
            (2, "B"),
            (1, "C"),
            (2, "B"),
            (3, "D"),
            (2, "E"),
            (1, "A"),
            (2, "F"),
            (3, "G"),
        ]);
        assert!(found(&a, "n#A#B"), "B under A");
        assert!(found(&a, "n#a # b"), "folded and trimmed per segment");
        assert!(found(&a, "n#C#B"), "the duplicate B under C");
        assert!(!found(&a, "n#A#E"), "E sits under C, not A");
        assert!(!found(&a, "n#A#D"), "D sits under C, not A");
        assert!(found(&a, "n#C#B#D"), "three levels");
        assert!(found(&a, "n#C#D"), "a grandchild is a descendant");
        assert!(
            !found(&a, "n#A#B#D"),
            "D is not under the B that is under A"
        );
        assert!(found(&a, "n#A#F#G"), "B under the second A, three levels");
        assert!(
            found(&a, "n#A#F"),
            "F is under the second of two A headings"
        );
        assert!(!found(&a, "n#B#A"), "A is not under B");
        assert!(!found(&a, "n#A#A"), "a heading is not its own descendant");
        assert!(found(&a, "n#E"), "a single segment matches anywhere");
        assert!(!found(&a, "n#Nope"), "a single segment that is missing");
        assert!(!found(&a, "n#A#Nope"), "a last segment that is missing");
    }

    #[test]
    fn a_nested_subpath_ends_at_the_next_heading_of_the_same_or_shallower_level() {
        // ## A / ### X / ## B / ### Y : Y is under B, not under A.
        let a = anchors_of(&[(2, "A"), (3, "X"), (2, "B"), (3, "Y")]);
        assert!(found(&a, "n#A#X"));
        assert!(!found(&a, "n#A#Y"));
        assert!(found(&a, "n#B#Y"));
        // A skipped level still nests: # A / ### Z.
        let skip = anchors_of(&[(1, "A"), (3, "Z")]);
        assert!(found(&skip, "n#A#Z"));
    }

    #[test]
    fn superseded_maps_through_unchanged() {
        assert!(matches!(
            map_outcome(read::SearchOutcome::Superseded, &|_| StatResult::Skipped),
            SearchOutcome::Superseded
        ));
    }

    // ---- changed_since_indexed (task #88; FR-NAV-02, US-05) ----
    //
    // The stat is the real `Vault::stat` over real files; only the index row is
    // fabricated, because a running watcher would otherwise re-index the edit.

    use serat_core::VaultPath;
    use serat_vault::Vault;
    use std::time::{Duration, SystemTime};

    fn hit(path: &str, indexed: (i64, u64), with_block: bool) -> read::SearchHit {
        read::SearchHit {
            path: path.to_owned(),
            title: None,
            kind: HitKind::Note,
            mime: None,
            sidecar_path: None,
            location: with_block.then(|| {
                read::HitLocation::Note(read::BlockLocation {
                    block_id: 1,
                    ord: 0,
                    heading_path: None,
                    byte_start: 0,
                    byte_end: 1,
                    note_hash: "h".into(),
                    in_properties: false,
                })
            }),
            snippet: None,
            rank: Some(0.0),
            indexed: Some(read::IndexedStat {
                mtime_ms: indexed.0,
                size: i64::try_from(indexed.1).expect("size"),
            }),
        }
    }

    // ---- locations (task #363; FR-NAV-08, FR-BIN-06) ----

    fn extracted(locator: &str) -> read::HitLocation {
        read::HitLocation::Asset(read::ExtractedLocation {
            block_id: 7,
            heading_path: Some("A > B".into()),
            locator: locator.into(),
        })
    }

    fn mapped(locator: &str) -> Option<Locator> {
        match map_location(extracted(locator)) {
            HitLocation::Asset(at) => {
                assert_eq!(
                    (at.block_id, at.heading_path.as_deref()),
                    (7, Some("A > B"))
                );
                at.locator
            }
            other @ HitLocation::Note(_) => panic!("{other:?}"),
        }
    }

    #[test]
    fn every_locator_kind_maps() {
        let cells = |sheet: Option<&str>, range: &str| Locator::Cells {
            sheet: sheet.map(str::to_owned),
            range: range.to_owned(),
        };
        for (text, expected) in [
            ("p:12", Locator::Page { page: 12 }),
            ("s:3", Locator::Slide { slide: 3 }),
            ("sec:0", Locator::Section { section: 0 }),
            ("sec:4", Locator::Section { section: 4 }),
            ("A1:D50", cells(None, "A1:D50")),
            ("Data!AA2:AB9", cells(Some("Data"), "AA2:AB9")),
            // A sheet may be named like a prefix, and may hold the separator.
            ("p:1!A1:A1", cells(Some("p:1"), "A1:A1")),
            ("a!b!A1:B2", cells(Some("a!b"), "A1:B2")),
        ] {
            assert_eq!(mapped(text), Some(expected), "{text}");
        }
    }

    // ---- hostile lengths (NFR-SEC-03; NFR-PRF-06) ----

    fn snippet_of(text: String) -> String {
        let mut found = hit("a.csv", (0, 0), true);
        found.snippet = Some(text);
        map_hit(found, None).snippet.expect("snippet")
    }

    /// One token as long as a block, before, as and after the match.
    #[test]
    fn a_snippet_with_a_huge_word_is_cut_around_the_first_match() {
        let huge = "\u{e9}".repeat(32 * 1024);
        for text in [
            format!("{huge} \u{2}due\u{3} after"),
            format!("\u{2}{huge}\u{3} after"),
            format!("\u{2}due\u{3} {huge}"),
            huge.clone(),
        ] {
            let cut = snippet_of(text.clone());
            assert!(cut.len() <= SNIPPET_BYTES, "{}", cut.len());
            assert!(cut.len() > SNIPPET_BYTES / 2, "{}", cut.len());
            assert_eq!(cut.matches('\u{2}').count(), usize::from(text != huge));
            assert_eq!(cut.matches('\u{2}').count(), cut.matches('\u{3}').count());
        }
        let around = snippet_of(format!("{huge} \u{2}due\u{3} {huge}"));
        assert!(around.contains("\u{e9} \u{2}due\u{3} \u{e9}"));
        assert!(around.starts_with(ELLIPSIS) && around.ends_with(ELLIPSIS));
        assert_eq!(snippet_of("\u{2}due\u{3}".into()), "\u{2}due\u{3}");
    }

    #[test]
    fn a_match_at_the_very_end_stays_whole() {
        let lead = "\u{6f22}".repeat(2000);
        for word in ["\u{e9}", "ab", "a", "abc"] {
            let found = format!("\u{2}{word}\u{3}");
            let cut = snippet_of(format!("{lead} {found}"));
            assert!(cut.ends_with(&found), "{word}: {cut:?}");
        }
    }

    #[test]
    fn a_stray_mark_does_not_take_the_window() {
        let filler = "x ".repeat(4000);
        for text in [
            format!("\u{2} {filler}\u{2}due\u{3} {filler}"),
            format!("\u{3} {filler}\u{2}due\u{3} {filler}"),
        ] {
            assert!(snippet_of(text).contains("\u{2}due\u{3}"));
        }
    }

    /// Characters of one to four bytes around a match of any length, at any place.
    #[test]
    fn a_cut_snippet_holds_the_whole_first_match_or_its_start() {
        let mut seed = 0x5eed_u64;
        let mut below = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % n as u64).expect("small")
        };
        let mut text = |length: usize, of: &[char]| -> String {
            (0..length).map(|_| of[below(of.len())]).collect()
        };
        let around = ['a', ' ', '\u{e9}', '\u{6f22}', '\u{1f600}'];
        let inside = ['Z', '\u{df}', '\u{20ac}', '\u{1d11e}'];
        let mut sizes = 0x1234_u64;
        let mut size = |n: u64| {
            sizes = sizes
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            usize::try_from((sizes >> 33) % n).expect("small")
        };
        let (mut whole, mut started) = (0, 0);
        for round in 0..4000 {
            let before = text([size(8), size(1500)][round % 2], &around);
            let after = text([size(8), size(1500)][round / 2 % 2], &around);
            let word = text(1 + [size(20), size(900)][round / 4 % 2], &inside);
            let found = format!("\u{2}{word}\u{3}");
            let cut = snippet_of(format!("{before}{found}{after}"));
            assert!(cut.len() <= SNIPPET_BYTES, "round {round}: {}", cut.len());
            if found.len() <= SNIPPET_BYTES - 2 * ELLIPSIS.len() {
                assert!(cut.contains(&found), "round {round}");
                whole += 1;
            } else {
                let start: String = found.chars().take(100).collect();
                assert!(cut.contains(&start), "round {round}");
                assert!(cut.matches('\u{3}').count() == 1, "round {round}");
                started += 1;
            }
        }
        assert!(whole > 1000 && started > 100, "{whole} {started}");
    }

    #[test]
    fn a_huge_heading_path_is_cut_on_a_character_boundary() {
        let mut location = extracted("p:1");
        if let read::HitLocation::Asset(at) = &mut location {
            at.heading_path = Some(format!("a{}", "\u{e9}".repeat(500_000)));
        }
        let HitLocation::Asset(at) = map_location(location) else {
            panic!("an asset location");
        };
        let path = at.heading_path.expect("path");
        assert_eq!(path.len(), NAME_BYTES - 1);
    }

    #[test]
    fn a_huge_sheet_name_is_cut_on_a_character_boundary() {
        let sheet = format!("a{}", "\u{e9}".repeat(500_000));
        let Some(Locator::Cells { sheet, range }) = mapped(&format!("{sheet}!A1:B2")) else {
            panic!("cells");
        };
        assert_eq!(
            (sheet.map(|s| s.len()), range.as_str()),
            (Some(NAME_BYTES - 1), "A1:B2")
        );
    }

    #[test]
    fn an_unreadable_locator_is_none_and_the_hit_stays() {
        for text in ["", "p:0", "p:x", "page 3", "A1", "s:-1", "!"] {
            assert_eq!(mapped(text), None, "{text:?}");
        }
    }

    /// The stat is of the file the block is in: a sidecar hit's own note, though the row
    /// is under its asset's path, and the binary for its own text.
    #[test]
    fn the_stat_is_made_on_the_file_the_block_is_in() {
        let dir = tempfile::tempdir().expect("dir");
        let vault = Vault::open(dir.path()).expect("vault");
        std::fs::write(dir.path().join("c.pdf"), "binary").expect("asset");
        std::fs::write(dir.path().join("c.pdf.md"), "sidecar").expect("sidecar");
        let of = |p: &str| vault.stat(&VaultPath::new(p).expect("path")).expect("stat");

        let mut sidecar = hit("c.pdf", of("c.pdf.md"), true);
        sidecar.sidecar_path = Some("c.pdf.md".into());
        let mut own = hit("c.pdf", of("c.pdf"), true);
        own.location = Some(extracted("p:1"));
        let asked = std::cell::RefCell::new(Vec::new());
        let stat = |p: &str| {
            asked.borrow_mut().push(p.to_owned());
            vault_stat(&vault, p)
        };
        let outcome = map_outcome(read::SearchOutcome::Hits(vec![sidecar, own]), &stat);
        assert_eq!(*asked.borrow(), ["c.pdf.md", "c.pdf"]);
        let SearchOutcome::Hits { items } = outcome else {
            panic!("{outcome:?}");
        };
        let flags: Vec<_> = items.iter().map(|h| h.changed_since_indexed).collect();
        assert_eq!(flags, [Some(false), Some(false)]);
    }

    fn vault_stat(vault: &Vault, p: &str) -> StatResult {
        match VaultPath::new(p).ok().and_then(|p| vault.stat(&p).ok()) {
            Some((m, s)) => StatResult::Got(m, s),
            None => StatResult::Failed,
        }
    }

    #[test]
    fn hits_after_the_deadline_or_a_supersession_are_not_stat_ed() {
        let slow = |_: &str| {
            std::thread::sleep(Duration::from_millis(30));
            StatResult::Got(0, 0)
        };
        let budgeted = budgeted_stat(Duration::from_millis(50), || false, slow);
        let got: Vec<_> = (0..10).map(|_| budgeted("a.md")).collect();
        assert!(got[0] == StatResult::Got(0, 0), "the first runs");
        assert!(
            got[3..].iter().all(|r| *r == StatResult::Skipped),
            "after the cutoff nothing is stat-ed: {got:?}"
        );

        let flag = std::cell::Cell::new(false);
        let budgeted = budgeted_stat(
            Duration::from_secs(60),
            || flag.get(),
            |_| StatResult::Failed,
        );
        assert_eq!(budgeted("a.md"), StatResult::Failed);
        flag.set(true);
        assert_eq!(budgeted("a.md"), StatResult::Skipped);
        flag.set(false);
        assert_eq!(budgeted("a.md"), StatResult::Skipped, "stays stopped");
    }

    fn flags(vault: &Vault, hits: Vec<read::SearchHit>) -> Vec<Option<bool>> {
        let stat = |p: &str| vault_stat(vault, p);
        match map_outcome(read::SearchOutcome::Hits(hits), &stat) {
            SearchOutcome::Hits { items } => {
                items.into_iter().map(|h| h.changed_since_indexed).collect()
            }
            other => panic!("{other:?}"),
        }
    }

    fn set_mtime(path: &Path, to: SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .expect("open")
            .set_modified(to)
            .expect("set mtime");
    }

    #[test]
    fn staleness_follows_the_catch_ups_comparator() {
        let dir = tempfile::tempdir().expect("dir");
        let vault = Vault::open(dir.path()).expect("vault");
        let file = dir.path().join("a.md");
        std::fs::write(&file, "aaaa").expect("write");
        let stat = |v: &Vault| {
            v.stat(&VaultPath::new("a.md").expect("path"))
                .expect("stat")
        };
        let indexed = stat(&vault);

        // Untouched.
        assert_eq!(
            flags(&vault, vec![hit("a.md", indexed, true)]),
            [Some(false)]
        );

        // Same size, bumped mtime, different bytes.
        std::fs::write(&file, "bbbb").expect("rewrite");
        set_mtime(&file, SystemTime::now() + Duration::from_secs(10));
        assert_eq!(
            flags(&vault, vec![hit("a.md", indexed, true)]),
            [Some(true)]
        );

        // Touched, identical bytes: the documented false positive.
        std::fs::write(&file, "aaaa").expect("restore");
        set_mtime(&file, SystemTime::now() + Duration::from_secs(20));
        assert_eq!(
            flags(&vault, vec![hit("a.md", indexed, true)]),
            [Some(true)]
        );

        // Edited with the same size and the same mtime: the documented false negative.
        std::fs::write(&file, "cccc").expect("edit");
        set_mtime(
            &file,
            SystemTime::UNIX_EPOCH + Duration::from_millis(indexed.0.unsigned_abs()),
        );
        assert_eq!(
            flags(&vault, vec![hit("a.md", indexed, true)]),
            [Some(false)]
        );

        // A different size is a change whatever the mtime says.
        std::fs::write(&file, "longer").expect("grow");
        set_mtime(
            &file,
            SystemTime::UNIX_EPOCH + Duration::from_millis(indexed.0.unsigned_abs()),
        );
        assert_eq!(
            flags(&vault, vec![hit("a.md", indexed, true)]),
            [Some(true)]
        );
    }

    #[test]
    fn the_51st_hit_and_a_blockless_hit_are_none_and_a_vanished_file_is_changed() {
        let dir = tempfile::tempdir().expect("dir");
        let vault = Vault::open(dir.path()).expect("vault");
        std::fs::write(dir.path().join("a.md"), "aaaa").expect("write");
        let indexed = vault
            .stat(&VaultPath::new("a.md").expect("path"))
            .expect("stat");

        let mut hits: Vec<_> = (0..STAT_HITS_PER_PAGE + 1)
            .map(|_| hit("a.md", indexed, true))
            .collect();
        hits.push(hit("gone.md", indexed, true));
        hits.push(hit("a.md", indexed, false));
        let got = flags(&vault, hits);
        assert!(got[..STAT_HITS_PER_PAGE].iter().all(|f| *f == Some(false)));
        assert_eq!(got[STAT_HITS_PER_PAGE], None, "the 51st hit is not stat-ed");
        assert_eq!(got[STAT_HITS_PER_PAGE + 1], None, "beyond 50, even if gone");
        assert_eq!(got[STAT_HITS_PER_PAGE + 2], None);

        // Within the first 50: a vanished file is Some(true), a blockless hit None.
        let got = flags(
            &vault,
            vec![hit("gone.md", indexed, true), hit("a.md", indexed, false)],
        );
        assert_eq!(got, [Some(true), None]);
    }

    fn make_db(db: &Path) {
        let c = rusqlite::Connection::open(db).expect("db");
        c.execute_batch("CREATE TABLE t(x);").expect("ddl");
    }

    #[test]
    fn the_search_slot_reuses_one_connection_until_the_epoch_moves() {
        let dir = tempfile::tempdir().expect("dir");
        let db = dir.path().join("index.db");
        make_db(&db);
        let epoch = HandleEpoch::default();
        let slot = SearchSlot::new(Arc::clone(&epoch));
        let a = slot.get(&db).expect("a");
        assert!(Arc::ptr_eq(&a, &slot.get(&db).expect("again")));
        // A different file with no new handle is not noticed: identity is the epoch,
        // not the path. (Not a remove-and-recreate of `db`: the slot holds `db` open,
        // and Windows refuses to delete an open SQLite file, #193.)
        let other = dir.path().join("other.db");
        make_db(&other);
        assert!(Arc::ptr_eq(&a, &slot.get(&other).expect("same epoch")));
        epoch.fetch_add(1, Ordering::SeqCst);
        let b = slot.get(&db).expect("b");
        assert!(!Arc::ptr_eq(&a, &b), "a new handle gets a new connection");
    }

    #[test]
    fn close_drops_the_connection_and_the_next_get_reopens() {
        let dir = tempfile::tempdir().expect("dir");
        let db = dir.path().join("index.db");
        make_db(&db);
        let slot = SearchSlot::new(HandleEpoch::default());
        let a = slot.get(&db).expect("a");
        let weak = Arc::downgrade(&a);
        drop(a);
        slot.close();
        assert!(weak.upgrade().is_none(), "the slot no longer holds it");
        let b = slot.get(&db).expect("reopened");
        assert!(weak.upgrade().is_none() && Arc::strong_count(&b) == 2);
    }

    fn keys_for(reader: &Reader, path: &str) -> Vec<(bool, Option<Vec<String>>)> {
        reader
            .backlinks(path)
            .expect("R2")
            .into_iter()
            .map(map_backlink)
            .map(|b| (b.block.is_none(), b.frontmatter_keys))
            .collect()
    }

    #[test]
    fn backlinks_carry_the_frontmatter_keys_of_the_real_parser_output() {
        // Task #86 (FR-NAV-04, US-03): real vault, real parser, real index.
        let vault = tempfile::tempdir().expect("vault");
        let idx = tempfile::tempdir().expect("index");
        let w = |name: &str, body: &str| std::fs::write(vault.path().join(name), body).expect("w");
        w("a.md", "# A\n");
        w("b.md", "# B\n");
        w(
            "n1.md",
            "---\nrelated: [[a]]\nauthor: [[b]]\n---\n\nbody [[a]]\n",
        );
        w(
            "n2.md",
            "---\nrelated:\n  - \"[[a]]\"\nauthor: [\"[[a]]\", \"[[b]]\"]\n---\n\nplain\n",
        );
        w("n3.md", "---\ntitle: x\n---\n\nonly body [[a]]\n");
        let source = serat_vault::Vault::open(vault.path()).expect("vault");
        serat_index::rebuild(
            &source,
            &serat_parse::CommonMarkParser,
            vault.path(),
            idx.path(),
        )
        .expect("rebuild");
        let reader = Reader::open(&index_path(idx.path())).expect("reader");

        let a = keys_for(&reader, "a.md");
        // Ordered by source path: n1 (frontmatter group, then body group), n2, n3.
        assert_eq!(
            a,
            vec![
                (true, Some(vec!["related".to_owned()])),
                (false, None),
                (true, Some(vec!["author".to_owned(), "related".to_owned()])),
                (false, None),
            ]
        );
        let b = keys_for(&reader, "b.md");
        assert_eq!(
            b,
            vec![
                (true, Some(vec!["author".to_owned()])),
                (true, Some(vec!["author".to_owned()])),
            ]
        );
    }

    #[test]
    fn a_link_with_an_escaped_pipe_in_a_table_has_its_backlink() {
        // Task #408 (FR-NAV-04, NFR-CMP-01): `[[a\|name]]` is how a table writes an
        // alias. Real vault, real parser, real index.
        let vault = tempfile::tempdir().expect("vault");
        let idx = tempfile::tempdir().expect("index");
        let w = |name: &str, body: &str| std::fs::write(vault.path().join(name), body).expect("w");
        w("a.md", "# A\n");
        w("t.md", "| x |\n|---|\n| [[a\\|name]] |\n");
        w("e.md", "| x |\n|---|\n| ![[a\\|100]] |\n");
        let source = serat_vault::Vault::open(vault.path()).expect("vault");
        serat_index::rebuild(
            &source,
            &serat_parse::CommonMarkParser,
            vault.path(),
            idx.path(),
        )
        .expect("rebuild");
        let reader = Reader::open(&index_path(idx.path())).expect("reader");
        let sources: Vec<String> = reader
            .backlinks("a.md")
            .expect("R2")
            .into_iter()
            .map(|link| link.source_path)
            .collect();
        assert_eq!(sources, ["e.md", "t.md"]);
    }
}
