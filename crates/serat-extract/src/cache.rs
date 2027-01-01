//! The extraction cache: `.serat/extract/` (ADR-0024 decision 2; FR-BIN-08, C-02).
//!
//! An entry is a [`CacheHeader`] line and then the worker's messages after `Hello`,
//! ending in `Done` or `Failed`. It is written to a temporary file in its own directory
//! and renamed, so a crash leaves no partial entry. Everything read back is checked as
//! if a worker had sent it: a vault can arrive from elsewhere with a cache in it.
//!
//! This module is the only writer under `.serat/extract/`. Every name it creates comes
//! from [`cache_entry_path`] (an enum, integers, hex digits) or is a counter, and it
//! follows no symbolic link (T-06).

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use serat_core::{ContentHash, VaultError};

use crate::contract::{
    CACHE_RECORD_VERSION, CacheHeader, ExtractorId, Limits, MAX_LINE_BYTES, Message,
    cache_entry_path,
};
use crate::version_of;

const TEMP_PREFIX: &str = ".tmp-";

/// The file whose modification time is the last clean-up's.
const STAMP: &str = "cleaned";

/// How much of an entry's end [`Cache::current`] reads for its last line. A terminal
/// message is far shorter: its detail is at most 512 bytes before JSON escaping.
const TAIL_BYTES: u64 = 8 * 1024;

/// Whether the folder is still the vault's, asked before a folder of the cache is made.
pub(crate) type Confirm = Box<dyn Fn() -> Result<(), VaultError> + Send + Sync>;

pub(crate) struct Cache {
    /// The vault's `.serat` directory.
    serat: PathBuf,
    pub confirm: Confirm,
}

/// A complete, checked entry.
#[derive(Debug)]
pub(crate) struct Entry {
    pub header: CacheHeader,
    pub terminal: Message,
    /// Positioned at the first message after the header.
    pub messages: BufReader<File>,
}

impl Cache {
    pub(crate) fn new(serat: PathBuf) -> Self {
        Self {
            serat,
            confirm: Box::new(|| Ok(())),
        }
    }

    /// `.serat/extract/<relative>`, having checked that no existing part of it is a
    /// link. With `create`, the missing directories are made.
    fn path(&self, relative: &str, create: bool) -> io::Result<PathBuf> {
        let mut path = self.serat.clone();
        let parts: Vec<&str> = relative.split('/').collect();
        for (depth, part) in std::iter::once("")
            .chain(std::iter::once("extract"))
            .chain(parts.iter().copied())
            .enumerate()
        {
            if depth > 0 {
                path.push(part);
            }
            // The last part is the entry's own name, never a directory.
            let is_file = depth == parts.len() + 1;
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(io::Error::other("a symbolic link in the cache path"));
                }
                Ok(meta) if !is_file && !meta.is_dir() => {
                    return Err(io::ErrorKind::NotADirectory.into());
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound && create && !is_file => {
                    // Task #399: no `.serat/` in an empty mount point.
                    (self.confirm)().map_err(io::Error::other)?;
                    match fs::create_dir(&path) {
                        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                        _ => {}
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound && create => {}
                Err(e) => return Err(e),
            }
        }
        Ok(path)
    }

    /// The path of an existing regular file for this key.
    fn existing(&self, id: ExtractorId, hash: ContentHash) -> Option<PathBuf> {
        let path = self
            .path(&cache_entry_path(id, &hash.to_hex())?, false)
            .ok()?;
        fs::symlink_metadata(&path)
            .is_ok_and(|meta| meta.is_file())
            .then_some(path)
    }

    /// The entry for this key, checked from end to end. One that is damaged is deleted.
    pub(crate) fn open(
        &self,
        id: ExtractorId,
        hash: ContentHash,
        limits: &Limits,
    ) -> Option<Entry> {
        let path = self.existing(id, hash)?;
        let entry = read_entry(&path, id, &hash.to_hex(), limits);
        if entry.is_err() {
            // Damaged. If it cannot be removed the next write replaces it.
            let _ = fs::remove_file(&path);
        }
        entry.ok()
    }

    /// Whether the entry for this key still serves, from its first and last lines.
    pub(crate) fn current(&self, id: ExtractorId, hash: ContentHash, limits: &Limits) -> bool {
        let read = || -> io::Result<bool> {
            let path = self.existing(id, hash).ok_or(io::ErrorKind::NotFound)?;
            let mut file = BufReader::new(File::open(path)?);
            let header = read_header(&mut file, id, &hash.to_hex())?;
            let mut file = file.into_inner();
            let length = file.metadata()?.len();
            file.seek(SeekFrom::Start(length.saturating_sub(TAIL_BYTES)))?;
            let mut tail = Vec::new();
            file.take(TAIL_BYTES).read_to_end(&mut tail)?;
            let last = tail
                .strip_suffix(b"\n")
                .ok_or_else(damaged)?
                .rsplit(|&b| b == b'\n')
                .next()
                .ok_or_else(damaged)?;
            let terminal: Message = serde_json::from_slice(last)?;
            if matches!(&terminal, Message::Done(done) if done.check().is_err()) {
                return Ok(false);
            }
            Ok(header.serves(&terminal, limits))
        };
        read().unwrap_or(false)
    }

    /// Start an entry. Nothing is visible under its key until [`Pending::commit`].
    pub(crate) fn begin(&self, mut header: CacheHeader) -> io::Result<Pending> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let relative =
            cache_entry_path(header.extractor, &header.hash).ok_or(io::ErrorKind::InvalidInput)?;
        let dest = self.path(&relative, true)?;
        let temp = dest.with_file_name(format!(
            "{TEMP_PREFIX}{}-{}-{}",
            std::process::id(),
            // A crash's leftover under a reused pid must not be in the way.
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos()),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        // The time is known only at the end. Reserve the longest number's width and
        // pad with spaces, which JSON ignores.
        header.extracted_at = i64::MIN;
        let line = serde_json::to_vec(&header)?;
        let mut pending = Pending {
            file: BufWriter::new(file),
            temp: Some(temp),
            dest,
            header,
            header_len: line.len(),
        };
        pending.line(&line)?;
        Ok(pending)
    }

    /// Record that a clean-up has just run. A vault with no cache gets no stamp.
    pub(crate) fn stamp_cleaned(&self) -> io::Result<()> {
        let path = self.path(STAMP, false).or_else(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                // `extract` itself may be there without the stamp.
                self.path("", false).map(|dir| dir.join(STAMP))
            } else {
                Err(e)
            }
        });
        let path = match path {
            Ok(path) => path,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        // `create_new` follows no link.
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map(drop)
    }

    /// Whether [`Cache::stamp_cleaned`] ran less than `age` ago.
    pub(crate) fn cleaned_within(&self, age: Duration) -> bool {
        self.path(STAMP, false)
            .and_then(fs::symlink_metadata)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|then| SystemTime::now().duration_since(then).ok())
            .is_some_and(|since| since < age)
    }

    /// Delete what no longer serves anything (ADR-0024 decision 2): entries of
    /// superseded versions, entries whose content `live` denies and that are older than
    /// `grace`, and temporary files a crash left. Call it only when no extraction is
    /// running. Asks `end` before each file and stops, answering `false`, once it is
    /// `true`.
    pub(crate) fn clean_up(
        &self,
        live: &dyn Fn(ContentHash) -> bool,
        grace: Duration,
        end: &dyn Fn() -> bool,
    ) -> io::Result<bool> {
        let root = match self.path(&format!("v{CACHE_RECORD_VERSION}"), false) {
            Ok(root) => root,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
            Err(e) => return Err(e),
        };
        for (version_dir, name) in directories(&root)? {
            let superseded = name.rsplit_once('-').is_some_and(|(format, version)| {
                version_of(format).is_some_and(|now| version != now.to_string())
            });
            for (shard, _) in directories(&version_dir)? {
                for entry in fs::read_dir(&shard)? {
                    if end() {
                        return Ok(false);
                    }
                    let entry = entry?;
                    let meta = entry.metadata()?;
                    if !meta.is_file() {
                        continue;
                    }
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    let old = meta
                        .modified()
                        .ok()
                        .and_then(|then| SystemTime::now().duration_since(then).ok())
                        .is_some_and(|age| age >= grace);
                    let orphan = name
                        .strip_suffix(".ndjson")
                        .and_then(|hex| ContentHash::from_hex(hex).ok())
                        .is_some_and(|hash| !live(hash));
                    if superseded || name.starts_with(TEMP_PREFIX) || (orphan && old) {
                        fs::remove_file(entry.path())?;
                    }
                }
                // Refused while anything is left in it, which is what is wanted.
                let _ = fs::remove_dir(&shard);
            }
            let _ = fs::remove_dir(&version_dir);
        }
        Ok(true)
    }
}

/// The real directories in `dir`, links left out.
fn directories(dir: &Path) -> io::Result<Vec<(PathBuf, String)>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            found.push((
                entry.path(),
                entry.file_name().to_string_lossy().into_owned(),
            ));
        }
    }
    Ok(found)
}

/// An entry being written. Dropped without [`Pending::commit`], it leaves nothing.
#[derive(Debug)]
pub(crate) struct Pending {
    file: BufWriter<File>,
    temp: Option<PathBuf>,
    dest: PathBuf,
    header: CacheHeader,
    header_len: usize,
}

impl Pending {
    pub(crate) fn line(&mut self, line: &[u8]) -> io::Result<()> {
        self.file.write_all(line)?;
        self.file.write_all(b"\n")
    }

    /// Drop every message written so far: a failure keeps no blocks.
    pub(crate) fn discard_messages(&mut self) -> io::Result<()> {
        let end = self.header_len as u64 + 1;
        self.file.flush()?;
        self.file.get_ref().set_len(end)?;
        self.file.seek(SeekFrom::Start(end))?;
        Ok(())
    }

    /// Write the terminal message and the time, and rename into place. No `fsync`: an
    /// entry a power cut damages fails its check, and is a miss.
    pub(crate) fn commit(mut self, terminal: &Message, extracted_at: i64) -> io::Result<()> {
        self.line(&serde_json::to_vec(terminal)?)?;
        self.header.extracted_at = extracted_at;
        let mut header = serde_json::to_vec(&self.header)?;
        header.resize(self.header_len, b' ');
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&header)?;
        self.file.flush()?;
        let temp = self.temp.take().ok_or(io::ErrorKind::Other)?;
        fs::rename(&temp, &self.dest).inspect_err(|_| {
            let _ = fs::remove_file(&temp);
        })
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(temp) = self.temp.take() {
            let _ = fs::remove_file(temp);
        }
    }
}

fn damaged() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

/// One whole line, without its newline. A line with no newline, or a longer one than a
/// worker may write, is damage.
fn read_line(from: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<()> {
    line.clear();
    from.by_ref()
        .take(MAX_LINE_BYTES as u64 + 1)
        .read_until(b'\n', line)?;
    if line.pop() == Some(b'\n') {
        Ok(())
    } else {
        Err(damaged())
    }
}

/// The next message of an entry that [`Cache::open`] has checked.
pub(crate) fn read_message(from: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<Message> {
    read_line(from, line)?;
    Ok(serde_json::from_slice(line)?)
}

fn read_header(from: &mut impl BufRead, id: ExtractorId, hash: &str) -> io::Result<CacheHeader> {
    let mut line = Vec::new();
    read_line(from, &mut line)?;
    let header: CacheHeader = serde_json::from_slice(&line)?;
    if header.record != CACHE_RECORD_VERSION
        || header.extractor != id
        || header.hash != hash
        // The placeholder `begin` writes: `commit` did not finish.
        || header.extracted_at < 0
    {
        return Err(damaged());
    }
    Ok(header)
}

fn read_entry(path: &Path, id: ExtractorId, hash: &str, limits: &Limits) -> io::Result<Entry> {
    let mut file = BufReader::new(File::open(path)?);
    let header = read_header(&mut file, id, hash)?;
    let start = file.stream_position()?;
    // Never the header's own limits, which whoever wrote the file chose. The
    // defaults keep an entry made under them readable when the limits are lowered.
    let ceiling = Limits::default();
    let max_blocks = limits.max_blocks.max(ceiling.max_blocks);
    let max_text = limits.max_text_bytes.max(ceiling.max_text_bytes);
    let mut text = 0u64;
    let mut line = Vec::new();
    let mut blocks = 0u32;
    let terminal = loop {
        match read_message(&mut file, &mut line)? {
            Message::Block(block) => {
                block.check(id.format).map_err(|_| damaged())?;
                blocks = blocks.checked_add(1).ok_or_else(damaged)?;
                text = text.saturating_add(block.text_bytes());
                if blocks > max_blocks || text > max_text {
                    return Err(damaged());
                }
            }
            Message::Done(done) if done.blocks == blocks && done.check().is_ok() => {
                break Message::Done(done);
            }
            failed @ Message::Failed { .. } if blocks == 0 => break failed,
            _ => return Err(damaged()),
        }
    };
    if !file.fill_buf()?.is_empty() {
        return Err(damaged());
    }
    file.seek(SeekFrom::Start(start))?;
    Ok(Entry {
        header,
        terminal,
        messages: file,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{DocumentMeta, Done, MAX_AUTHOR_BYTES, MAX_DATE_BYTES, MAX_TITLE_BYTES};

    /// Task #399: at a no, no `.serat/` and no folder under it is made.
    #[test]
    fn a_folder_is_made_only_at_a_yes() {
        let dir = tempfile::tempdir().expect("temp");
        let serat = dir.path().join(".serat");
        let mut cache = Cache::new(serat.clone());
        cache.confirm = Box::new(|| {
            Err(VaultError::NotFound {
                path: String::new(),
            })
        });
        assert!(cache.path("ab/entry", true).is_err());
        assert!(!serat.exists(), "made in a folder that was refused");
        cache.confirm = Box::new(|| Ok(()));
        cache.path("ab/entry", true).expect("made");
        assert!(serat.join("extract/ab").is_dir());
    }

    /// [`Cache::current`] finds the last line in the entry's tail, whatever its
    /// metadata (ADR-0024 Amendment 2).
    #[test]
    fn the_largest_terminal_line_fits_the_tail() {
        let meta = DocumentMeta {
            title: Some("\"".repeat(MAX_TITLE_BYTES)),
            author: Some("\\".repeat(MAX_AUTHOR_BYTES)),
            created: Some("9".repeat(MAX_DATE_BYTES)),
            modified: Some("9".repeat(MAX_DATE_BYTES)),
        };
        let done = Message::Done(Done {
            blocks: u32::MAX,
            page_count: Some(u32::MAX),
            needs_ocr: false,
            truncated: false,
            meta: Some(meta),
        });
        let line = serde_json::to_vec(&done).expect("a line");
        assert!((line.len() as u64) < TAIL_BYTES, "{}", line.len());
    }
}
