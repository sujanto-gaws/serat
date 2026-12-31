//! The extraction boundary (ADR-0024 decision 3): what `serat-index`'s queue asks of
//! `serat-extract`, and what `serat-extract` asks of the vault.
//!
//! Domain types only. The worker protocol's wire types are in
//! `contracts/extractor.rs` and are converted to these, so the wire can change without
//! touching the index.
//!
//! Serves: FR-BIN-07, FR-BIN-08, FR-BIN-09, FR-BIN-10, NFR-REL-03.

use std::path::PathBuf;

use crate::error::VaultError;
use crate::hash::ContentHash;
use crate::path::VaultPath;

/// Which extractor, at which version: `assets.extractor` and `assets.extractor_ver`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExtractorVersion {
    /// The format's lowercase name.
    pub name: &'static str,
    /// The extractor's own version, from 1.
    pub version: u32,
}

/// One block of a binary: a `blocks` row with a locator and no byte range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedBlock {
    /// The value for `blocks.kind`.
    pub kind: &'static str,
    /// The value for `blocks.heading_level`; `Some` only for a heading.
    pub heading_level: Option<u8>,
    /// Plain text.
    pub text: String,
    /// The canonical locator text for `blocks.locator` (FR-BIN-06).
    pub locator: String,
    /// Enclosing headings, outermost first.
    pub heading_path: Vec<String>,
}

/// The blocks of one outcome, in document order, read from the finished cache entry as
/// they are asked for. An `Err` means the entry could not be read to its end: the
/// caller leaves the row `pending`.
pub type ExtractedBlocks = Box<dyn Iterator<Item = std::io::Result<ExtractedBlock>> + Send>;

/// How one extraction ended.
pub enum ExtractionOutcome {
    /// The document was read.
    Extracted {
        /// Who read it.
        extractor: ExtractorVersion,
        /// `assets.extracted_at`, unix seconds.
        extracted_at: i64,
        /// Pages, slides or sheets.
        page_count: Option<u32>,
        /// Pages with no text layer.
        needs_ocr: bool,
        /// A limit was reached and the text is incomplete.
        truncated: bool,
        /// The blocks.
        blocks: ExtractedBlocks,
    },
    /// A failure that belongs to the file. It is in the cache: store it on the row.
    Failed {
        /// Who failed.
        extractor: ExtractorVersion,
        /// `assets.extracted_at`, unix seconds.
        extracted_at: i64,
        /// `assets.extract_error`.
        error: String,
    },
    /// A failure that belongs to the moment or the machine. Nothing is cached: leave
    /// the row `pending`, to be tried again at the next open.
    Deferred {
        /// The failure kind's name, for a log.
        error: String,
    },
    /// The file needs a worker and the platform cannot confine one, so no new
    /// extraction is made this session. Leave the row `pending`, set it aside and say
    /// so (NFR-SEC-03). Rows the cache answers are still served (ADR-0024 Amendment 3).
    Off {
        /// What could not be applied, for the reason shown: at most 512 bytes, and no
        /// path or name of the user's machine or vault (ADR-0024 Amendment 9 §6).
        detail: String,
    },
    /// No extractor claims the file, or its worker is not installed (FR-BIN-10).
    Unavailable,
}

impl std::fmt::Debug for ExtractionOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Extracted {
                extractor,
                truncated,
                ..
            } => write!(f, "Extracted({extractor:?}, truncated: {truncated})"),
            Self::Failed { error, .. } => write!(f, "Failed({error})"),
            Self::Deferred { error } => write!(f, "Deferred({error})"),
            Self::Off { detail } => f.debug_struct("Off").field("detail", detail).finish(),
            Self::Unavailable => f.write_str("Unavailable"),
        }
    }
}

/// Implemented by `serat-extract`. Answers from the cache or by running a worker.
pub trait AssetExtractor: Send + Sync {
    /// The extractor for this MIME type, or `None` (FR-BIN-10).
    fn claims(&self, mime: &str) -> Option<ExtractorVersion>;

    /// Returns only when the outcome is known. Never partial. `hash` is the asset
    /// row's `notes.hash`.
    fn extract(&self, path: &VaultPath, hash: ContentHash) -> ExtractionOutcome;

    /// Whether the cache still answers for these bytes as it did. Reads one entry's
    /// first and last lines. Asked at open for failed and truncated rows only.
    fn is_current(&self, mime: &str, hash: ContentHash) -> bool;

    /// Stop every running worker and run no more, for good: each `extract` in flight
    /// returns `Deferred` soon after. For closing or switching the vault.
    fn shutdown(&self) {}
}

/// Implemented by `serat_vault::Vault`; used by `serat-extract` to find the file.
pub trait AssetLocator: Send + Sync {
    /// The absolute path, after the containment check (T-07). An online-only file is
    /// refused and never downloaded (ADR-0018).
    ///
    /// # Errors
    ///
    /// Why the file may not or cannot be opened.
    fn locate(&self, path: &VaultPath) -> Result<PathBuf, VaultError>;
}
