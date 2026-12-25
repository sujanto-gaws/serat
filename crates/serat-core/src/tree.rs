//! The file tree's model: per-directory order, and the stream's ordering rules
//! (ADR-0015 §1; FR-VLT-01, FR-VLT-04, FR-BIN-03).
//!
//! Pure data and logic, no I/O (architecture §2.1). Two things live here because
//! both sources of a tree, the index read and the streaming walk, and the live
//! watcher path must agree on them byte for byte:
//!
//! * **Order.** Directories first, then files; case-insensitive by name under
//!   [`fold_case`]; ties broken by byte order. Decided here, once, so the front end
//!   never sorts and cannot disagree with Rust's collation.
//! * **What was sent.** [`TreeModel`] keeps the listings it has handed out. That is
//!   what lets an identical catch-up listing cost nothing, lets a live create name
//!   the sibling it follows, and is what makes the two ordering obligations of
//!   ADR-0015 §1 hold:
//!   1. a listing sent after a remove already reflects that remove, and
//!   2. an upsert into a directory that has not been listed yet is superseded by
//!      that directory's listing.
//!
//! The model is not thread-safe on purpose. Whoever owns the channel keeps it behind
//! the same lock as the send, so that the order of mutations is the order of the
//! stream (`serat_vault::TreeSession` does).
//!
//! # Snapshots
//!
//! A listing is built from a directory read that took time. [`TreeModel::begin_snapshot`]
//! marks "the state of the world as of now"; every live change made after it is
//! remembered until [`TreeModel::end_snapshot`], and [`TreeModel::list`] overlays those
//! changes on the read it is handed. That is what upholds obligations 1 and 2: the read
//! may be older than a remove already on the stream, and the overlay stops the removed
//! name coming back.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::fold::fold_case;
use crate::note::{NoteKind, SourceEntry};
use crate::path::VaultPath;

/// What a tree entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TreeKind {
    /// A Markdown note.
    Note,
    /// Any other file.
    Asset,
    /// A directory.
    Dir,
}

/// A directory entry as a source found it: a name and a kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawEntry {
    /// File or directory name, no path.
    pub name: String,
    /// What it is.
    pub kind: TreeKind,
    /// Size in bytes, for a file whose walk was asked for metadata; 0 otherwise.
    pub size: u64,
    /// Modification time, milliseconds since the Unix epoch, under the same condition;
    /// 0 otherwise.
    pub mtime_ms: i64,
    /// Whether the file's bytes are on this machine, under the same condition; `None`
    /// otherwise, and where the platform gives no signal (ADR-0018 item 2).
    pub local: Option<bool>,
}

impl RawEntry {
    /// An entry with a name and a kind only: the no-index walk, which FR-VLT-01 times.
    #[must_use]
    pub fn new(name: impl Into<String>, kind: TreeKind) -> Self {
        Self {
            name: name.into(),
            kind,
            size: 0,
            mtime_ms: 0,
            local: None,
        }
    }

    /// The same entry carrying the metadata the open's catch-up compares.
    #[must_use]
    pub fn with_metadata(mut self, size: u64, mtime_ms: i64) -> Self {
        self.size = size;
        self.mtime_ms = mtime_ms;
        self
    }

    /// The same entry carrying the locality read from that metadata.
    #[must_use]
    pub fn with_local(mut self, local: Option<bool>) -> Self {
        self.local = local;
        self
    }
}

/// Turn the listing of one directory into the `SourceEntry`s of its files.
///
/// Pure (ADR-0015 section 2, *One walk at open*): the consumer of the tree walk
/// accumulates these as the listings stream and calls `Reconciler::catch_up` once the
/// walk completes, because removal needs the complete set. `dir` is the vault-relative
/// directory (`""` for the root); a note becomes `NoteKind::Note`, any other file
/// `NoteKind::Asset`, and directories are dropped. Size and mtime are whatever the
/// entries carry: real only from a walk that was asked for metadata. A name that does
/// not form a valid `VaultPath` is skipped, as the walks do (it is in the refusal log).
#[must_use]
pub fn source_entries(dir: &str, entries: &[RawEntry]) -> Vec<SourceEntry> {
    entries
        .iter()
        .filter_map(|entry| {
            let kind = match entry.kind {
                TreeKind::Note => NoteKind::Note,
                TreeKind::Asset => NoteKind::Asset,
                TreeKind::Dir => return None,
            };
            let joined = if dir.is_empty() {
                entry.name.clone()
            } else {
                format!("{dir}/{}", entry.name)
            };
            Some(SourceEntry {
                path: VaultPath::new(joined).ok()?,
                kind,
                size: entry.size,
                mtime_ms: entry.mtime_ms,
                local: entry.local,
            })
        })
        .collect()
}

/// An entry as the tree displays it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEntry {
    /// File or directory name, no path.
    pub name: String,
    /// What it is.
    pub kind: TreeKind,
    /// An asset whose sidecar note (`<name>.md`, ADR-0005) is folded into this entry
    /// and not listed separately (FR-BIN-03).
    pub sidecar: bool,
    /// `Some(false)` for a file known to be online-only; `None` otherwise (ADR-0018).
    pub local: Option<bool>,
}

/// One message of the tree stream, minus the two that are about the stream and not
/// the tree (`Complete`, `WalkSettled`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeOp {
    /// The complete, final-order contents of one directory.
    Listing {
        /// Vault-relative directory; `""` is the root.
        dir: String,
        /// Display order.
        entries: Vec<TreeEntry>,
    },
    /// One entry created, or changed what it displays as.
    Upsert {
        /// Parent directory.
        dir: String,
        /// The entry.
        entry: TreeEntry,
        /// The sibling it follows; `None` = first.
        after: Option<String>,
    },
    /// One entry gone. A directory takes its subtree with it.
    Remove {
        /// Parent directory.
        dir: String,
        /// Entry name.
        name: String,
    },
}

/// Where in a directory an entry sorts. Directories before files, then the folded
/// name, then the raw name so that two names folding alike still have one order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SortKey {
    is_file: bool,
    folded: String,
    name: String,
}

impl SortKey {
    fn new(name: &str, kind: TreeKind) -> Self {
        Self {
            is_file: kind != TreeKind::Dir,
            folded: fold_case(name),
            name: name.to_owned(),
        }
    }
}

/// The raw contents of one directory, as last sent.
#[derive(Debug, Default)]
struct DirState {
    names: HashMap<String, TreeKind>,
    /// Names of the online-only files among them.
    cold: HashSet<String>,
    order: BTreeSet<SortKey>,
}

impl DirState {
    fn from_raw(raw: Vec<RawEntry>) -> Self {
        let mut state = Self::default();
        for entry in raw {
            state.set_local(&entry.name, entry.local);
            state.insert(entry.name, entry.kind);
        }
        state
    }

    /// `None` is "not looked", which changes nothing.
    fn set_local(&mut self, name: &str, local: Option<bool>) {
        match local {
            Some(false) => {
                self.cold.insert(name.to_owned());
            }
            Some(true) => {
                self.cold.remove(name);
            }
            None => {}
        }
    }

    /// Insert, replacing an entry of the same name.
    fn insert(&mut self, name: String, kind: TreeKind) {
        self.drop_name(&name);
        self.order.insert(SortKey::new(&name, kind));
        self.names.insert(name, kind);
    }

    fn remove(&mut self, name: &str) {
        self.cold.remove(name);
        self.drop_name(name);
    }

    fn drop_name(&mut self, name: &str) {
        if let Some(kind) = self.names.remove(name) {
            self.order.remove(&SortKey::new(name, kind));
        }
    }

    /// How `name` displays, or `None` if it is absent or folded into an asset.
    fn display(&self, name: &str) -> Option<TreeEntry> {
        let kind = *self.names.get(name)?;
        let mut sidecar = false;
        match kind {
            TreeKind::Dir => {}
            TreeKind::Note => {
                if let Some(stem) = name.strip_suffix(".md")
                    && self.names.get(stem) == Some(&TreeKind::Asset)
                {
                    return None;
                }
            }
            TreeKind::Asset => {
                sidecar = self.names.get(&format!("{name}.md")) == Some(&TreeKind::Note);
            }
        }
        Some(TreeEntry {
            name: name.to_owned(),
            kind,
            sidecar,
            local: (kind != TreeKind::Dir && self.cold.contains(name)).then_some(false),
        })
    }

    /// Every displayed entry, in display order.
    fn entries(&self) -> Vec<TreeEntry> {
        self.order
            .iter()
            .filter_map(|key| self.display(&key.name))
            .collect()
    }

    /// The displayed sibling before `name`, or `None` if it is first.
    fn after(&self, name: &str) -> Option<String> {
        let kind = *self.names.get(name)?;
        let key = SortKey::new(name, kind);
        self.order
            .range(..key)
            .rev()
            .find_map(|prior| self.display(&prior.name))
            .map(|entry| entry.name)
    }

    fn files(&self) -> usize {
        self.names.values().filter(|k| **k != TreeKind::Dir).count()
    }
}

/// A point in the model's history that a directory read is taken against.
#[derive(Debug, Clone, Copy)]
pub struct Snapshot(u64);

/// What the stream has said about each directory, and the rules that keep it
/// consistent. See the module documentation.
#[derive(Debug, Default)]
pub struct TreeModel {
    dirs: HashMap<String, DirState>,
    generation: u64,
    outstanding: u32,
    /// Live changes made while a snapshot was outstanding: `(dir, name)` to the
    /// generation of the change and the state it left (`None` = removed).
    overlay: HashMap<(String, String), (u64, Option<TreeKind>)>,
    /// Full path to the generation of the latest remove of it while a snapshot was
    /// outstanding. Separate from `overlay` and never overwritten by a later upsert:
    /// a directory removed and re-created is still a directory whose older reads
    /// describe a tree that no longer exists (ADR-0015 §1, obligation 1).
    removed: HashMap<String, u64>,
    /// Full paths the index holds as online-only: what fills in entries the walk took no
    /// stat for (ADR-0018 item 2).
    not_local: HashSet<String>,
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

impl TreeModel {
    /// An empty model: nothing has been sent.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Start a directory read (or a batch of them). Pair with [`Self::end_snapshot`].
    pub fn begin_snapshot(&mut self) -> Snapshot {
        self.outstanding += 1;
        Snapshot(self.generation)
    }

    /// The read is over; once none is outstanding the overlay is dropped.
    pub fn end_snapshot(&mut self, _snapshot: Snapshot) {
        self.outstanding = self.outstanding.saturating_sub(1);
        if self.outstanding == 0 {
            self.removed.clear();
            self.overlay.clear();
        }
    }

    /// The listing of every directory sent so far, as the messages a new receiver needs
    /// to hold the same tree: the root first, then by depth, then by path, so a parent
    /// always precedes its children (task #68; ADR-0015 §1, breadth-first). Pure: it
    /// does not change the model, and the in-flight snapshot bookkeeping (`overlay`,
    /// `removed`) stays where it is, so a walk still running keeps applying it to the
    /// listings it has yet to offer.
    #[must_use]
    pub fn replay(&self) -> Vec<TreeOp> {
        let depth = |dir: &str| {
            if dir.is_empty() {
                0
            } else {
                dir.matches('/').count() + 1
            }
        };
        let mut dirs: Vec<&String> = self.dirs.keys().collect();
        dirs.sort_by(|a, b| depth(a).cmp(&depth(b)).then_with(|| a.cmp(b)));
        dirs.into_iter()
            .map(|dir| TreeOp::Listing {
                dir: dir.clone(),
                entries: self.dirs[dir].entries(),
            })
            .collect()
    }

    /// Whether a listing for `dir` has been produced.
    #[must_use]
    pub fn is_listed(&self, dir: &str) -> bool {
        self.dirs.contains_key(dir)
    }

    /// Files (notes and assets) in the directories listed so far, counted before any
    /// sidecar fold: the number `Complete.entries` reports against the manifest.
    #[must_use]
    pub fn file_count(&self) -> usize {
        self.dirs.values().map(DirState::files).sum()
    }

    /// Whether this directory, or any directory above it, was removed after `snapshot`,
    /// whatever has been created in its place since.
    fn removed_since(&self, snapshot: Snapshot, dir: &str) -> bool {
        if self.removed.is_empty() || dir.is_empty() {
            return false;
        }
        dir.match_indices('/')
            .map(|(i, _)| &dir[..i])
            .chain(std::iter::once(dir))
            .any(|path| self.removed.get(path).is_some_and(|g| *g > snapshot.0))
    }

    /// Offer a directory read taken against `snapshot`. Returns the messages to send:
    /// the listing, then an empty listing for each folder the overlay added to it that
    /// has none (created between this read and now, so no walk will ever queue it).
    /// Empty when the read would repeat what was sent, or when the directory (or an
    /// ancestor) was removed since the read began, even if it has been re-created: the
    /// read describes a tree that no longer exists, and whoever re-created it lists it.
    pub fn list(&mut self, snapshot: Snapshot, dir: &str, raw: Vec<RawEntry>) -> Vec<TreeOp> {
        if self.removed_since(snapshot, dir) {
            return Vec::new();
        }
        // A read that did not look keeps what was already known. With nothing known to be
        // online-only, the usual case, no entry is looked at twice (FR-VLT-01).
        let was_cold = self.dirs.get(dir).map(|old| &old.cold);
        let keep: Vec<String> =
            if self.not_local.is_empty() && was_cold.is_none_or(HashSet::is_empty) {
                Vec::new()
            } else {
                raw.iter()
                    .filter(|e| e.local.is_none())
                    .filter(|e| {
                        was_cold.is_some_and(|cold| cold.contains(&e.name))
                            || self.not_local.contains(&join(dir, &e.name))
                    })
                    .map(|e| e.name.clone())
                    .collect()
            };
        let mut state = DirState::from_raw(raw);
        state.cold.extend(keep);
        let mut added_dirs = Vec::new();
        for ((d, name), (generation, kind)) in &self.overlay {
            if d == dir && *generation > snapshot.0 {
                match kind {
                    Some(kind) => {
                        state.insert(name.clone(), *kind);
                        if *kind == TreeKind::Dir {
                            added_dirs.push(join(dir, name));
                        }
                    }
                    None => state.remove(name),
                }
            }
        }
        if let Some(old) = self.dirs.get(dir) {
            if old.names == state.names && old.cold == state.cold {
                return Vec::new();
            }
            let gone: Vec<String> = old
                .names
                .iter()
                .filter(|(name, kind)| {
                    **kind == TreeKind::Dir && state.names.get(*name) != Some(kind)
                })
                .map(|(name, _)| join(dir, name))
                .collect();
            for path in gone {
                self.drop_subtree(&path);
            }
        }
        let entries = state.entries();
        self.dirs.insert(dir.to_owned(), state);
        let mut ops = vec![TreeOp::Listing {
            dir: dir.to_owned(),
            entries,
        }];
        added_dirs.sort();
        for child in added_dirs {
            if !self.dirs.contains_key(&child) {
                self.dirs.insert(child.clone(), DirState::default());
                ops.push(TreeOp::Listing {
                    dir: child,
                    entries: Vec::new(),
                });
            }
        }
        ops
    }

    /// An entry was created (or is the new name of a rename). Returns the messages
    /// to send, in order: nothing if `dir` has not been listed, because that
    /// directory's listing will carry the entry.
    pub fn upsert(&mut self, dir: &str, entry: RawEntry) -> Vec<TreeOp> {
        self.record(dir, &entry.name, Some(entry.kind));
        let RawEntry {
            name, kind, local, ..
        } = entry;
        let local = local.or_else(|| {
            (!self.not_local.is_empty() && self.not_local.contains(&join(dir, &name)))
                .then_some(false)
        });
        let Some(previous) = self.dirs.get(dir).map(|s| s.names.get(&name).copied()) else {
            return Vec::new();
        };
        let mut ops = self.change(dir, &name, |state| {
            state.set_local(&name, local);
            state.insert(name.clone(), kind);
        });
        if previous == Some(TreeKind::Dir) && kind != TreeKind::Dir {
            self.drop_subtree(&join(dir, &name));
        }
        if kind == TreeKind::Dir && previous != Some(TreeKind::Dir) {
            // A new folder is empty until a listing says otherwise; without this it
            // would sit pending in the front end for ever.
            let child = join(dir, &name);
            if !self.dirs.contains_key(&child) {
                self.dirs.insert(child.clone(), DirState::default());
                ops.push(TreeOp::Listing {
                    dir: child,
                    entries: Vec::new(),
                });
            }
        }
        ops
    }

    /// Replace the set of online-only paths, and say which listed entries now display
    /// differently.
    pub fn set_not_local(&mut self, paths: HashSet<String>) -> Vec<TreeOp> {
        let mut changed: Vec<(&String, bool)> = paths
            .difference(&self.not_local)
            .map(|p| (p, false))
            .chain(self.not_local.difference(&paths).map(|p| (p, true)))
            .collect();
        changed.sort();
        let changed: Vec<(String, bool)> = changed
            .into_iter()
            .map(|(path, local)| (path.clone(), local))
            .collect();
        self.not_local = paths;
        let mut ops = Vec::new();
        for (path, local) in changed {
            let (dir, name) = split(&path);
            if self
                .dirs
                .get(dir)
                .is_some_and(|state| state.names.contains_key(name))
            {
                ops.extend(self.change(dir, name, |state| state.set_local(name, Some(local))));
            }
        }
        ops
    }

    /// An entry was deleted (or is the old name of a rename).
    pub fn remove(&mut self, dir: &str, name: &str) -> Vec<TreeOp> {
        self.record(dir, name, None);
        self.drop_subtree(&join(dir, name));
        self.change(dir, name, |state| state.remove(name))
    }

    fn record(&mut self, dir: &str, name: &str, kind: Option<TreeKind>) {
        self.generation += 1;
        if self.outstanding > 0 {
            self.overlay
                .insert((dir.to_owned(), name.to_owned()), (self.generation, kind));
            if kind.is_none() {
                self.removed.insert(join(dir, name), self.generation);
            }
        }
    }

    fn drop_subtree(&mut self, path: &str) {
        let prefix = format!("{path}/");
        self.dirs
            .retain(|dir, _| dir != path && !dir.starts_with(&prefix));
    }

    /// Apply `mutate` to a listed directory and say what changed on screen; nothing
    /// if the directory has not been listed.
    ///
    /// A change to one name can change how two others display: an asset appearing
    /// folds its `.md` sidecar away, and a sidecar appearing marks its asset. So the
    /// messages are computed over every name the change can reach, by comparing how
    /// each displayed before and after. Removes go first and upserts in display order,
    /// so the sibling each upsert follows is already in the front end's list.
    fn change(&mut self, dir: &str, name: &str, mutate: impl FnOnce(&mut DirState)) -> Vec<TreeOp> {
        let Some(state) = self.dirs.get_mut(dir) else {
            return Vec::new();
        };
        let mut reach = vec![name.to_owned(), format!("{name}.md")];
        if let Some(stem) = name.strip_suffix(".md") {
            reach.push(stem.to_owned());
        }
        let before: Vec<Option<TreeEntry>> = reach.iter().map(|n| state.display(n)).collect();
        mutate(state);
        let mut ops = Vec::new();
        let mut upserts = Vec::new();
        for (name, before) in reach.iter().zip(before) {
            let remove = || TreeOp::Remove {
                dir: dir.to_owned(),
                name: name.clone(),
            };
            match (before, state.display(name)) {
                (Some(_), None) => ops.push(remove()),
                (Some(old), Some(new)) if old != new => {
                    if old.kind != new.kind {
                        ops.push(remove());
                    }
                    upserts.push(new);
                }
                (None, Some(new)) => upserts.push(new),
                _ => {}
            }
        }
        upserts.sort_by_key(|entry| SortKey::new(&entry.name, entry.kind));
        for entry in upserts {
            let after = state.after(&entry.name);
            ops.push(TreeOp::Upsert {
                dir: dir.to_owned(),
                entry,
                after,
            });
        }
        ops
    }
}

/// Group `(vault-relative path, kind)` rows (kind is `Note` or `Asset`) into one
/// listing's raw entries per directory, **root first, then breadth-first** (ADR-0015
/// §2's warm path). Directories appear as the ancestors of the files given; a
/// directory holding no file anywhere beneath it is absent, by design.
#[must_use]
pub fn group_listings<'a>(
    rows: impl IntoIterator<Item = (&'a str, TreeKind)>,
) -> Vec<(String, Vec<RawEntry>)> {
    let mut map: HashMap<&str, Vec<RawEntry>> = HashMap::new();
    map.insert("", Vec::new());
    for (path, kind) in rows {
        let (dir, name) = split(path);
        let mut created = Vec::new();
        let mut current = dir;
        while !map.contains_key(current) {
            map.insert(current, Vec::new());
            created.push(current);
            current = split(current).0;
        }
        for new_dir in created {
            let (parent, name) = split(new_dir);
            if let Some(siblings) = map.get_mut(parent) {
                siblings.push(RawEntry::new(name, TreeKind::Dir));
            }
        }
        if let Some(siblings) = map.get_mut(dir) {
            siblings.push(RawEntry::new(name, kind));
        }
    }
    let mut listings: Vec<(String, Vec<RawEntry>)> = map
        .into_iter()
        .map(|(dir, entries)| (dir.to_owned(), entries))
        .collect();
    listings.sort_by_cached_key(|(dir, _)| {
        let depth = if dir.is_empty() {
            0
        } else {
            dir.matches('/').count() + 1
        };
        (depth, dir.clone())
    });
    listings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_online_only_set_marks_listed_and_later_entries_and_a_blind_read_keeps_it() {
        let note = |name: &str| RawEntry::new(name, TreeKind::Note);
        let cold = |ops: &[TreeOp]| -> Vec<(String, Option<bool>)> {
            ops.iter()
                .flat_map(|op| match op {
                    TreeOp::Listing { entries, .. } => entries.clone(),
                    TreeOp::Upsert { entry, .. } => vec![entry.clone()],
                    TreeOp::Remove { .. } => Vec::new(),
                })
                .map(|e| (e.name, e.local))
                .collect()
        };
        let mut model = TreeModel::new();
        let snapshot = model.begin_snapshot();
        model.list(snapshot, "", vec![note("a.md")]);
        let marked = model.set_not_local(HashSet::from(["a.md".into(), "b.md".into()]));
        assert_eq!(cold(&marked), [("a.md".to_owned(), Some(false))]);
        // A walk that took no stat changes nothing.
        assert!(model.list(snapshot, "", vec![note("a.md")]).is_empty());
        assert_eq!(
            cold(&model.upsert("", note("b.md"))),
            [("b.md".to_owned(), Some(false))]
        );
        let cleared = model.set_not_local(HashSet::new());
        assert_eq!(
            cold(&cleared),
            [("a.md".to_owned(), None), ("b.md".to_owned(), None)]
        );
    }
}
