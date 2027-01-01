//! Extraction of text from binaries: the registry, the cache and the supervision of
//! worker processes (ADR-0004, ADR-0024). It parses no format.
//!
//! [`Extractor`] is the whole API: `serat_core::AssetExtractor` for `serat-index`'s
//! queue, `shutdown` included, plus [`Extractor::clean_up`].
//!
//! Serves: FR-BIN-07, FR-BIN-08, FR-BIN-10, FR-BIN-19, NFR-REL-03, NFR-PRF-09,
//! NFR-SEC-03. Contract: `contracts/extractor.rs`. A worker is confined on Linux and
//! Windows; elsewhere the cache answers and nothing is run.

use std::io::{self, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serat_core::{
    AssetExtractor, AssetLocator, ContentHash, ExtractedBlock, ExtractedBlocks, ExtractionOutcome,
    ExtractorVersion, VaultError, VaultPath, mime_for_extension, mime_for_path,
};

#[path = "../../../contracts/extractor.rs"]
pub mod contract;

mod cache;
mod child;
mod versions;

use cache::{Cache, Entry};
use child::{Job, Spawner, Verdict};
use contract::{
    Block, BlockKind, CACHE_RECORD_VERSION, CacheHeader, ExtractorId, FailureKind, Format, Limits,
    Message,
};
pub use versions::EXTRACTOR_VERSIONS;

/// How long an entry that matches no asset is kept (ADR-0024 decision 2).
pub const ORPHAN_GRACE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The extractor's identity for a format, at this build's version.
#[must_use]
pub fn extractor_id(format: Format) -> ExtractorId {
    ExtractorId {
        format,
        version: EXTRACTOR_VERSIONS[format as usize],
    }
}

fn version_of(name: &str) -> Option<u32> {
    Format::ALL
        .iter()
        .find(|format| format.as_str() == name)
        .map(|&format| extractor_id(format).version)
}

/// The format that reads this MIME type. Each is named by its extension, so the MIME
/// strings stay in `serat-core`'s one table. TSV has no format of its own: the CSV
/// worker finds the delimiter.
fn format_of(mime: &str) -> Option<Format> {
    if mime_for_extension("tsv") == Some(mime) {
        return Some(Format::Csv);
    }
    Format::ALL
        .into_iter()
        .find(|format| mime_for_extension(format.as_str()) == Some(mime))
}

/// The extractor for one vault.
pub struct Extractor {
    workers: PathBuf,
    limits: Limits,
    locator: Arc<dyn AssetLocator>,
    cache: Cache,
    spawner: Spawner,
    shutdown: AtomicBool,
    /// Set by the first `ConfinementUnavailable`, for the rest of the session.
    off: OnceLock<String>,
    /// Feeder threads alive, hung ones included.
    feeders: Arc<AtomicUsize>,
}

impl std::fmt::Debug for Extractor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Extractor")
            .field("workers", &self.workers)
            .finish_non_exhaustive()
    }
}

impl Extractor {
    /// `workers` is the directory of the app's own installation that holds the worker
    /// binaries, and must be absolute: they are never looked for on `PATH`.
    /// `serat_dir` is the vault's `.serat`.
    ///
    /// # Errors
    ///
    /// A relative `workers`, or no thread to spawn from.
    pub fn new(
        workers: PathBuf,
        serat_dir: PathBuf,
        locator: Arc<dyn AssetLocator>,
        limits: Limits,
    ) -> io::Result<Self> {
        if !workers.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the worker directory must be absolute",
            ));
        }
        Ok(Self {
            workers,
            limits,
            locator,
            cache: Cache::new(serat_dir),
            spawner: Spawner::new()?,
            shutdown: AtomicBool::new(false),
            off: OnceLock::new(),
            feeders: Arc::default(),
        })
    }

    /// Have `confirm` asked before the cache makes a folder, `.serat/` included; at an
    /// error none is made and nothing is cached. A vault passes the question whether its
    /// folder is still its own (task #399).
    #[must_use]
    pub fn confirm_folders_with(
        mut self,
        confirm: impl Fn() -> Result<(), VaultError> + Send + Sync + 'static,
    ) -> Self {
        self.cache.confirm = Box::new(confirm);
        self
    }

    /// Kill every running worker and run no more. Each `extract` in flight returns
    /// `Deferred` within a few tens of milliseconds, even one whose read of the vault's
    /// file hangs. For closing or switching the vault (ADR-0024 decision 4).
    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Relaxed);
    }

    /// Delete cache entries that serve nothing. `live` says whether an asset still has
    /// this content. Call it after a completed catch-up with the queue empty.
    ///
    /// # Errors
    ///
    /// The cache directory could not be read, or a file in it not removed.
    pub fn clean_up(&self, live: &dyn Fn(ContentHash) -> bool) -> io::Result<()> {
        self.clean_up_until(live, &|| false)
    }

    /// [`Extractor::clean_up`], ended early once `end` answers `true`. A clean-up cut
    /// short is not recorded as one.
    ///
    /// # Errors
    ///
    /// As [`Extractor::clean_up`].
    pub fn clean_up_until(
        &self,
        live: &dyn Fn(ContentHash) -> bool,
        end: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        if self.cache.clean_up(live, ORPHAN_GRACE, end)? {
            self.cache.stamp_cleaned()?;
        }
        Ok(())
    }

    /// Whether [`Extractor::clean_up`] succeeded less than `age` ago.
    #[must_use]
    pub fn cleaned_within(&self, age: Duration) -> bool {
        self.cache.cleaned_within(age)
    }

    /// Whether any format's worker is installed.
    #[must_use]
    pub fn has_workers(&self) -> bool {
        Format::ALL.into_iter().any(|format| self.installed(format))
    }

    fn worker(&self, format: Format) -> PathBuf {
        self.workers.join(format!(
            "{}{}",
            format.worker_name(),
            std::env::consts::EXE_SUFFIX
        ))
    }

    fn installed(&self, format: Format) -> bool {
        self.worker(format).is_file()
    }

    fn outcome(&self, id: ExtractorId, entry: Entry) -> ExtractionOutcome {
        let extractor = core_version(id);
        let extracted_at = entry.header.extracted_at;
        match entry.terminal {
            Message::Done(done) => ExtractionOutcome::Extracted {
                extractor,
                extracted_at,
                page_count: done.page_count,
                needs_ocr: done.needs_ocr,
                truncated: done.truncated,
                blocks: blocks(entry.messages),
            },
            Message::Failed { kind, .. } => ExtractionOutcome::Failed {
                extractor,
                extracted_at,
                error: name_of(kind),
            },
            Message::Hello { .. } | Message::Block(_) => deferred(FailureKind::Io),
        }
    }

    fn run(&self, id: ExtractorId, path: &VaultPath, hash: ContentHash) -> ExtractionOutcome {
        // A second go at the same bytes under the same limits counts: a timeout is
        // retried once.
        let attempts = self
            .cache
            .open(id, hash, &self.limits)
            .filter(|old| old.header.limits == self.limits)
            .map_or(1, |old| old.header.attempts.saturating_add(1));
        let header = CacheHeader {
            record: CACHE_RECORD_VERSION,
            extractor: id,
            hash: hash.to_hex(),
            extracted_at: 0,
            limits: self.limits,
            attempts,
        };
        let Ok(mut pending) = self.cache.begin(header) else {
            return deferred(FailureKind::Io);
        };
        let job = Job {
            worker: self.worker(id.format),
            id,
            limits: self.limits,
            hash: hash.to_hex(),
            locator: Arc::clone(&self.locator),
            path: path.clone(),
            spawner: &self.spawner,
            feeders: &self.feeders,
            shutdown: &self.shutdown,
        };
        let terminal = match child::run(job, &mut pending) {
            Verdict::Done(done) => Message::Done(done),
            Verdict::Missing => return ExtractionOutcome::Unavailable,
            Verdict::Cache | Verdict::Shutdown => return deferred(FailureKind::Io),
            Verdict::Failed {
                kind,
                hello_accepted,
                detail,
            } => {
                if kind == FailureKind::ConfinementUnavailable {
                    let detail = self.off.get_or_init(|| shown_detail(detail)).clone();
                    return ExtractionOutcome::Off { detail };
                }
                if !kind.is_cacheable(hello_accepted) {
                    return deferred(kind);
                }
                if pending.discard_messages().is_err() {
                    return deferred(FailureKind::Io);
                }
                Message::Failed { kind, detail }
            }
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
            });
        if pending.commit(&terminal, now).is_err() {
            return deferred(FailureKind::Io);
        }
        match self.cache.open(id, hash, &self.limits) {
            Some(entry) => self.outcome(id, entry),
            None => deferred(FailureKind::Io),
        }
    }
}

/// Most bytes of why extraction is off (ADR-0024 Amendment 9 §6).
const OFF_DETAIL_BYTES: usize = 512;

/// What stands for the rest of a text from where a path begins in it.
const HIDDEN_PATH: &str = "(path)";

/// What may be shown of why no worker can run: at most [`OFF_DETAIL_BYTES`], cut at a
/// character boundary, and no path of the user's machine. A path may hold spaces, so
/// where it ends is not known, and the text is cut where the first one begins. A name
/// relative to the container's own folder, which is Serat's, stays. Whatever is left
/// out goes to stderr.
fn shown_detail(detail: String) -> String {
    let mut shown = match path_start(&detail) {
        Some(at) => format!("{}{HIDDEN_PATH}", &detail[..at]),
        None => detail.clone(),
    };
    shown.truncate(shown.floor_char_boundary(OFF_DETAIL_BYTES));
    if shown != detail {
        eprintln!("serat-extract: extraction is off: {detail}");
    }
    shown
}

/// Where the first absolute path in `text` begins: a drive, a share, a root or a home.
fn path_start(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let separator = |at: usize| matches!(bytes.get(at), Some(b'/' | b'\\'));
    (0..bytes.len()).find(|&at| {
        let starts_a_word = at == 0 || b" \t\r\n\"'`(<[=:,".contains(&bytes[at - 1]);
        let drive = bytes[at].is_ascii_alphabetic()
            && bytes.get(at + 1) == Some(&b':')
            && separator(at + 2)
            && (at == 0 || !bytes[at - 1].is_ascii_alphanumeric());
        let share = bytes[at] == b'\\' && bytes.get(at + 1) == Some(&b'\\');
        let root = starts_a_word
            && matches!(bytes[at], b'/' | b'\\' | b'~')
            && bytes.get(at + 1).is_some_and(|b| !b.is_ascii_whitespace());
        drive || share || root
    })
}

impl AssetExtractor for Extractor {
    fn claims(&self, mime: &str) -> Option<ExtractorVersion> {
        let format = format_of(mime)?;
        self.installed(format)
            .then(|| core_version(extractor_id(format)))
    }

    fn extract(&self, path: &VaultPath, hash: ContentHash) -> ExtractionOutcome {
        let Some(format) = format_of(mime_for_path(path.as_str())) else {
            return ExtractionOutcome::Unavailable;
        };
        let id = extractor_id(format);
        // The cache first: it needs no worker and no confinement (FR-BIN-08).
        if let Some(entry) = self.cache.open(id, hash, &self.limits)
            && entry.header.serves(&entry.terminal, &self.limits)
        {
            return self.outcome(id, entry);
        }
        if !self.installed(format) {
            return ExtractionOutcome::Unavailable;
        }
        if let Some(detail) = self.off.get() {
            return ExtractionOutcome::Off {
                detail: detail.clone(),
            };
        }
        if self.shutdown.load(Ordering::Relaxed) {
            return deferred(FailureKind::Io);
        }
        self.run(id, path, hash)
    }

    fn is_current(&self, mime: &str, hash: ContentHash) -> bool {
        format_of(mime)
            .is_some_and(|format| self.cache.current(extractor_id(format), hash, &self.limits))
    }

    fn shutdown(&self) {
        Extractor::shutdown(self);
    }
}

fn core_version(id: ExtractorId) -> ExtractorVersion {
    ExtractorVersion {
        name: id.format.as_str(),
        version: id.version,
    }
}

/// The snake_case name the contract gives the kind.
fn name_of(kind: FailureKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn deferred(kind: FailureKind) -> ExtractionOutcome {
    ExtractionOutcome::Deferred {
        error: name_of(kind),
    }
}

/// The blocks of a checked entry, read as they are asked for.
fn blocks(mut from: BufReader<std::fs::File>) -> ExtractedBlocks {
    let mut line = Vec::new();
    let mut ended = false;
    Box::new(std::iter::from_fn(move || {
        if ended {
            return None;
        }
        match cache::read_message(&mut from, &mut line) {
            Ok(Message::Block(block)) => Some(Ok(core_block(block))),
            Ok(Message::Done(_)) => {
                ended = true;
                None
            }
            Ok(_) => {
                ended = true;
                Some(Err(io::ErrorKind::InvalidData.into()))
            }
            Err(e) => {
                ended = true;
                Some(Err(e))
            }
        }
    }))
}

fn core_block(block: Block) -> ExtractedBlock {
    ExtractedBlock {
        kind: block.kind.as_index_kind(),
        heading_level: match block.kind {
            BlockKind::Heading { level } => Some(level),
            BlockKind::Para | BlockKind::List | BlockKind::Table => None,
        },
        locator: block.locator.to_string(),
        text: block.text,
        heading_path: block.heading_path,
    }
}

#[cfg(test)]
mod tests {
    /// The supervisor's own text, which no worker's cut has touched.
    #[test]
    fn a_long_reason_is_cut_on_a_character_boundary() {
        let shown = super::shown_detail(format!("x{}", "\u{e9}".repeat(600)));
        assert_eq!(shown, format!("x{}", "\u{e9}".repeat(255)));
    }

    #[test]
    fn a_path_of_any_form_is_not_shown() {
        for (detail, expected) in [
            (r"grant: C:\Users\Ada Lovelace\Vault\a.pdf", "grant: (path)"),
            (r"open '\\host\share\Ada'", "open '(path)"),
            (r"(\??\C:\Users\Ada)", "((path)"),
            ("landlock: /home/ada/vault: denied", "landlock: (path)"),
            ("cache in ~/Vault", "cache in (path)"),
            ("D:/Ada/x", "(path)"),
            // Not paths of the machine.
            (
                r"a link in the container's folder: AC\Temp",
                r"a link in the container's folder: AC\Temp",
            ),
            (
                "create: Access is denied. (os error 5)",
                "create: Access is denied. (os error 5)",
            ),
            ("read and/or execute / none", "read and/or execute / none"),
        ] {
            assert_eq!(super::shown_detail(detail.to_owned()), expected, "{detail}");
        }
    }

    use super::*;

    #[test]
    fn every_format_is_claimed_by_its_own_mime_type() {
        for format in Format::ALL {
            let mime = mime_for_extension(format.as_str()).expect("in the table");
            assert_eq!(format_of(mime), Some(format));
            assert_eq!(extractor_id(format).format, format);
        }
        assert_eq!(format_of("text/tab-separated-values"), Some(Format::Csv));
        assert_eq!(format_of("image/png"), None);
    }
}
