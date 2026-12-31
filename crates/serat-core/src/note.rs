//! Notes and the message the pipeline passes between its stages.

use serde::{Deserialize, Serialize};

use crate::{
    block::Block, field::Field, hash::ContentHash, link::Link, path::VaultPath,
    refused::RefusedValue, schema::Declaration, span::ByteRange, task::Task,
};

/// Whether a vault file is parsed or extracted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    /// A Markdown note. Parsed by `serat-parse`.
    Note,
    /// Anything else: a PDF, a spreadsheet, an image. Its blocks come from an
    /// extractor in P2 (architecture §7); until then it indexes with its path and
    /// its sidecar and nothing more, which is design goal 5 — degrade, do not break.
    Asset,
}

/// What `serat-vault` knows about a file without looking inside it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteMeta {
    /// Vault-relative path.
    pub path: VaultPath,
    /// BLAKE3 of the bytes. The hash gate compares this against `notes.hash` and
    /// discards the event when they match (architecture §3.1 step 3), which is what
    /// makes a sync tool touching mtime cost a hash instead of a parse.
    pub hash: ContentHash,
    /// Note or asset.
    pub kind: NoteKind,
    /// Size in bytes.
    pub size: u64,
    /// Modification time, milliseconds since the Unix epoch.
    ///
    /// Recorded for display and for ordering, never for change detection: mtime is
    /// unreliable across sync tools and filesystems, which is the whole reason the
    /// hash gate exists.
    pub mtime_ms: i64,
}

/// What `serat-parse` produces from one note's bytes.
///
/// Everything here is anchored by byte range into the bytes it was parsed from, and
/// is only valid for those bytes — which is why the meta's hash travels with it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ParsedNote {
    /// The note's title: its first level-1 heading, or its `title` field, or its
    /// filename stem. Resolving that order is the parser's job.
    pub title: Option<String>,
    /// The value of the `type` field, which is what a typed query's outer scan
    /// filters on (`ix_notes_type`, architecture §4.4). `None` for an untyped note,
    /// and an untyped note is always valid.
    pub note_type: Option<String>,
    /// Blocks in document order.
    pub blocks: Vec<Block>,
    /// Fields from frontmatter and from the body.
    pub fields: Vec<Field>,
    /// Links and embeds.
    pub links: Vec<Link>,
    /// Tasks.
    pub tasks: Vec<Task>,
    /// What the note declares, if it is a type note (ADR-0021).
    pub declaration: Option<Box<Declaration>>,
    /// Frontmatter values that were refused or read only in part (`fields_refused`).
    #[serde(default)]
    pub refused: Vec<RefusedValue>,
    /// What the frontmatter says, for full-text search. Not one of `blocks`, so no
    /// body block's `ord` depends on it.
    #[serde(default)]
    pub properties: Option<Box<Properties>>,
}

/// The values of a note's frontmatter as written, without keys and comments (FR-STR-01,
/// US-09; architecture §4.5, ruling for task #380).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Properties {
    /// One value, or one line of one, per line.
    pub text: String,
    /// The frontmatter's bytes, delimiters included.
    pub range: ByteRange,
}

/// Why a note's text is not in the index (`notes.unread_reason`; US-05, FR-NAV-01,
/// FR-VLT-01; architecture §3.1.2, rulings for tasks #402 and #404). A closed set: a new
/// reason is a new index version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnreadReason {
    /// The parser failed on the text.
    ParserFailed,
    /// The bytes are not UTF-8.
    NotUtf8,
    /// The disk refused the read, so there are no bytes.
    NotReadable,
}

impl UnreadReason {
    /// The value stored in the column.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ParserFailed => "parser_failed",
            Self::NotUtf8 => "not_utf8",
            Self::NotReadable => "not_readable",
        }
    }

    /// The reason a stored value names, if it is one of the three.
    #[must_use]
    pub fn from_stored(value: &str) -> Option<Self> {
        [Self::ParserFailed, Self::NotUtf8, Self::NotReadable]
            .into_iter()
            .find(|reason| reason.as_str() == value)
    }
}

/// One unit of work for the index writer.
///
/// This is the message on ADR-0001's channel, and the reason `serat-vault` does not
/// depend on `serat-index`: the pipeline produces values of this type and hands them
/// to something implementing [`IndexWriter`](crate::traits::IndexWriter), which in a
/// test is a `Vec` and in the application is the actor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum IndexOp {
    /// A note whose content changed, already parsed. Replaces every row for that
    /// path: blocks are identified by position, so a partial update would have to
    /// diff them, and re-inserting a note's rows inside the batch transaction is
    /// cheaper than being clever.
    UpsertNote {
        /// File identity and hash.
        meta: NoteMeta,
        /// Parse output for exactly those bytes.
        parsed: Box<ParsedNote>,
        /// Why `parsed` holds a title only, when the parser refused the bytes.
        #[serde(default)]
        unread: Option<UnreadReason>,
    },
    /// An asset: recorded, not parsed.
    UpsertAsset {
        /// File identity and hash.
        meta: NoteMeta,
    },
    /// A file whose bytes are not on this machine: a path-only row, `local = 0` with
    /// an empty hash, and no blocks, links or properties (ADR-0018 item 6, C4). It
    /// replaces every row for the path, which is how freeing space demotes a note.
    UpsertNotLocal {
        /// Vault-relative path.
        path: VaultPath,
        /// Note or asset.
        kind: NoteKind,
        /// Size in bytes, from the stat.
        size: u64,
        /// Modification time, ms since the epoch, from the stat.
        mtime_ms: i64,
    },
    /// A note the disk would not let us read, and that the index holds no text for: a
    /// row by name only, `local = 1` with an empty hash and the reason `not_readable`.
    /// It replaces every row for the path.
    UpsertNotReadable {
        /// Vault-relative path.
        path: VaultPath,
        /// Size in bytes, from the stat.
        size: u64,
        /// Modification time, ms since the epoch, from the stat.
        mtime_ms: i64,
    },
    /// The file is gone.
    Remove {
        /// Vault-relative path.
        path: VaultPath,
    },
    /// The file moved. Distinct from remove-then-insert so backlinks survive the
    /// move rather than being deleted and rediscovered.
    Rename {
        /// Where it was.
        from: VaultPath,
        /// Where it is.
        to: VaultPath,
    },
    /// The file's content is what the index holds but its mtime moved (a sync tool,
    /// a restore): record the new mtime and nothing else, so the open-time
    /// comparison stops re-reading the file. Metadata-only: no parse, and no column
    /// but `notes.mtime` changes. Applies only to a row still holding `hash`, the
    /// bytes the mtime was observed with; if the row has since been replaced,
    /// renamed over or removed it is a no-op, and the next comparison checks the
    /// file again. A recorded mtime must never be newer than the bytes it sits beside
    /// (ADR-0015 section 2).
    TouchMtime {
        /// Vault-relative path.
        path: VaultPath,
        /// Hash of the bytes the mtime was observed with.
        hash: ContentHash,
        /// The mtime observed with the bytes whose hash matched, ms since the epoch.
        mtime_ms: i64,
    },
}

impl IndexOp {
    /// The path this operation concerns; for a rename, the destination.
    #[must_use]
    pub fn path(&self) -> &VaultPath {
        match self {
            Self::UpsertNote { meta, .. } | Self::UpsertAsset { meta } => &meta.path,
            Self::Remove { path }
            | Self::TouchMtime { path, .. }
            | Self::UpsertNotLocal { path, .. }
            | Self::UpsertNotReadable { path, .. } => path,
            Self::Rename { to, .. } => to,
        }
    }
}

/// A file's bytes together with the identity of exactly those bytes.
///
/// The pair travels together because a byte range is only meaningful against the
/// bytes it was computed from: handing a caller bytes without the hash is how a parse
/// result ends up attributed to a file that has since changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedNote {
    /// Identity, hash and stat data.
    pub meta: NoteMeta,
    /// The bytes, exactly as they are on disk. No decoding and no line-ending
    /// translation: the parser records byte offsets into this.
    pub bytes: Vec<u8>,
}

/// One indexable file, as a [`NoteSource`](crate::NoteSource) found it.
///
/// No hash: hashing means reading every byte, and enumerating a vault should not cost
/// what indexing it does. The rebuild reads and hashes as it goes.
///
/// It carries `kind`, `size` and `mtime_ms` because the walk already had them —
/// `read_dir` returns the metadata — and discarding them would make the rebuild
/// re-derive the kind from the extension and re-stat 20,000 files it has already
/// statted, inside a 30 s budget (F-29b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceEntry {
    /// Vault-relative path.
    pub path: VaultPath,
    /// Whether this file is parsed or extracted.
    pub kind: NoteKind,
    /// Size in bytes.
    pub size: u64,
    /// Modification time, milliseconds since the Unix epoch. For display and
    /// ordering only — change detection is the hash gate's job.
    pub mtime_ms: i64,
    /// Whether the bytes are on this machine, from the walk's own stat
    /// ([`crate::locality::is_local`]); `None` where the platform gives no signal.
    /// `Some(false)` means: do not read it (ADR-0018).
    pub local: Option<bool>,
}
