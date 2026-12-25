# ADR-0024: Extraction runs one worker binary per format, caches beside the index, and is orchestrated in serat-index

**Status:** proposed (task #235; review by rust-core-dev, tauri-app-dev and test-engineer owed) · **Date:** 2026-12-25 · **Serves:** FR-BIN-04, FR-BIN-05, FR-BIN-06, FR-BIN-07, FR-BIN-08, FR-BIN-09, FR-BIN-10, FR-BIN-19, FR-NAV-08, NFR-SEC-03, NFR-REL-03, NFR-PRF-09, US-20, US-21, US-22, US-23
**Honours:** C-02, C-06, ADR-0001 (one writer), ADR-0002 (rebuild, not migrate), ADR-0004 (a child process), ADR-0005 (sidecars), ADR-0011 (which producer may block), ADR-0018 (online-only files, proposed)
**Defines:** `contracts/extractor.rs`; amends architecture §2.1, §4.6 and §7

## Context

ADR-0004 decided that extraction runs in a short-lived child with limits and no network. It left open where the parsers live, where the cache lives, and who drives the work. Architecture §2.1 fixes one side: `serat-extract` owns the registry, the cache and the supervision of children, and does not parse any format. It also named extraction as a possible trigger for a `serat-pipeline` crate: "the second orchestrator that must not link SQLite".

What the code already gives:

- `notes.hash` of an asset is the BLAKE3 of its bytes. `NoteSource::load` computes it in the rebuild and on the watcher path, so the cache key costs no extra read.
- `upsert_asset` writes the asset row with no knowledge of extraction, and replaces the row when the content changes. The cascade removes the old blocks.
- A rebuild deletes `index.db`, `index.db-wal` and `index.db-shm` by name (`crates/serat-index/src/rebuild.rs`) and touches nothing else in `.serat/`.
- `IndexWriter` offers no blocking submit, by design (ADR-0011). Only code inside `serat-index` can reach one.

## Options considered

**Where the parsers live**

1. **One sibling crate per format, `serat-extract-<fmt>`.** Rejected. As libraries linked into one worker, they need seven internal edges the dependency rule forbids. As seven binaries, they have no permitted place to share the confinement and protocol code, so the security boundary would be written seven times.
2. **One worker binary holding every format.** It has one file to sign and no rule crossing. Rejected because every process would then carry all the parsers and their dependencies, and one format could not be left out or withdrawn by itself.
3. **One child binary per format, all built from one crate, `serat-extract-worker`.** Chosen.
4. **Re-running the app's own executable as the worker.** Rejected: that binary links the webview and will link a network client in P4 (T-03).

**Who orchestrates**

1. **`serat-index`, through traits declared in `serat-core`.** Chosen.
2. **A `serat-pipeline` crate.** Rejected; see decision 3.
3. **`serat-extract`, taking an `IndexWriter`.** It crosses no rule. Rejected: it would need a trait to ask the index what is pending, and a blocking submit on the trait from which ADR-0011 deliberately left it out.
4. **`serat-app`.** Rejected: the queue is domain logic, which §2.1 keeps out of the shell.

**Where the cache lives**

1. **`.serat/extract/` in the vault.** Chosen.
2. **The operating system's per-user cache directory.** It would survive deleting the whole of `.serat/`. Rejected: it puts the text of the user's documents outside the vault folder, where they would not look for it, and moving a vault would lose it.
3. **Tables in the index.** Rejected by ADR-0002 and the header of `schema/001_init.sql`: every schema change would discard the cache.

## Decision

### 1. One child binary per format, from one crate

`serat-extract-worker` is a new crate with one binary target per format: `serat-extract-pdf`, `serat-extract-csv` and so on. Its library holds what they share: reading the request, applying the confinement, hashing the input and writing messages. A binary holds one parser and its version number. The crate may depend on `serat-core` and on nothing else internal. **No crate depends on it.** `serat-extract` knows the workers only as files to run, so the dependency rule is not crossed.

The first implementation task adds the crate to `POLICY` in `crates/serat-core/tests/dependency_rule.rs` with a forbid-list: no HTTP client, no `tokio`, no `rusqlite`, no `comrak`. `serat-extract` keeps its own list.

A worker that is not installed means its format has no extractor. That is the `unavailable` state (FR-BIN-10), not an error.

### 2. The cache is `.serat/extract/`, keyed by content hash and extractor version

An entry is `v1/<format>-<version>/<first two hex digits>/<hash>.ndjson`, as `cache_entry_path` in the contract computes. Its first line repeats the key. The rest is the worker's own messages.

- **Losing it costs time and nothing else (C-02).** The same bytes and version give the same output.
- **It survives an index rebuild** (FR-BIN-08, US-23). Deleting the whole `.serat/` folder deletes it too, and the files are then extracted again. The glossary defines the index as the database in `.serat/`, so this reading meets FR-BIN-08; the open question below asks product-analyst to confirm it.
- **Writing is atomic:** a temporary file in the same directory, then a rename. An entry that does not parse, does not end in a terminal message or does not name its own key is a miss, is deleted, and is extracted again.
- **A failure that belongs to the file is cached** (`FailureKind::is_cacheable`). Otherwise every rebuild would wait out the time limit again on a file that hangs. A failure that belongs to the moment, such as a file that could not be opened, is not cached.
- **An entry records the limits it was made under, and a result shaped by a limit is a miss once the limits differ** (`CacheHeader::serves`). The limits are not in the key: a complete result stays valid when they change, so raising one re-extracts only the files it stopped. **A timeout gets one later retry under the same limits**, because the clock measures the machine as well as the file. The second timeout stands.
- **The version is the extractor's, not the crate's.** It is bumped whenever output could change, including by a library upgrade. Only that format is extracted again.
- **A change of record format ships a reader for the old one.** This is ADR-0002's exception: the cache is migrated.
- **Clean-up runs after a completed catch-up with the queue empty.** It deletes entries of superseded versions, and entries that match no asset and are older than 7 days. The delay covers a file moved or a branch switched. It also means that the text of a deleted document can remain for that long (threat-model.md, Assets).

`serat-extract` is the only writer there. It is given the directory by `serat-app` and refuses to use it if `.serat` or `extract` is a symbolic link, as `update_serat_file` does.

### 3. Orchestration is in serat-index, and the pipeline crate is not triggered

The trigger has two parts, and only the first is met. Extraction is a second orchestrator. But the part that must not link SQLite is the worker and its supervisor, and they do not: both are outside `serat-index`. What remains is a loop with the index at both ends. It selects the pending rows, asks for each file's blocks, and submits them. That is the same shape as `rebuild`, and it needs the blocking submit only `serat-index` has.

`serat-core` gains two traits:

```rust
/// Implemented by serat-extract. Answers from the cache or by running a worker.
pub trait AssetExtractor: Send + Sync {
    /// The extractor for this MIME type, or `None` (FR-BIN-10).
    fn claims(&self, mime: &str) -> Option<ExtractorVersion>;
    /// Returns only when the outcome is known. Never partial. The outcome hands its
    /// blocks out a group at a time from the finished cache entry, so a large document
    /// is not held in the app's memory (NFR-PRF-07).
    fn extract(&self, path: &VaultPath, hash: ContentHash) -> ExtractionOutcome;
    /// Whether the cache still answers for these bytes as it did. Reads one entry's
    /// first and last lines. Asked at open for failed and truncated rows only.
    fn is_current(&self, mime: &str, hash: ContentHash) -> bool;
}

/// Implemented by serat_vault::Vault; used by serat-extract to find the file.
pub trait AssetLocator: Send + Sync {
    /// The absolute path, after the containment check (T-07). An online-only file is
    /// refused and never downloaded (ADR-0018).
    fn locate(&self, path: &VaultPath) -> Result<PathBuf, VaultError>;
}
```

`ExtractorVersion` and `ExtractionOutcome` are domain types in `serat-core`. `serat-extract` converts the contract's wire types to them, so the wire can change without touching the index. The exact signatures are the implementing task's.

`serat-index` still learns nothing about formats and opens no vault file, so §2.1's constraint holds. **The trigger stays in force for P4:** embedding is judged by the same test.

### 4. The row comes first, and extraction has its own queue (FR-BIN-09)

1. `upsert_asset` writes the row as `pending` and does not wait. Neither the rebuild nor the watcher path calls the extractor.
2. The queue starts only once the index is `Ready` and the catch-up is complete. It runs min(cores − 1, 4) supervising threads, and at least one. Workers run at lowered priority.
3. **The pending set is the index's own.** There is no second list to lose. At open, a row whose state disagrees with the registry returns to `pending`: a format that has gained an extractor, or one with a newer version. So do failed and truncated rows for which `is_current` is false: the failure was not cacheable, the limits have changed, or a timeout is owed its one retry. A complete row is never asked about, so a deleted cache does not empty the index.
4. Results are applied in groups of at most 500 blocks, and the queue waits for each group to commit before sending the next. A save therefore waits behind one group at most, not behind a 900-page PDF (NFR-PRF-03). The figure is provisional until measured.
5. The first group deletes blocks left by an interrupted run. The state becomes `extracted` with the last group, in the same transaction. A crash in between leaves `pending`.
6. **Every group carries the content hash and applies only while `notes.hash` equals it.** A late result for changed bytes is discarded.
7. Closing or switching a vault kills the workers. Their rows are still `pending`.

**NFR-PRF-09 measures this path alone.** The unit is one asset, from leaving the queue to the commit of its last group, reported per format in MiB/s, and in pages/s where there are pages. An empty cache and a full cache are separate arms; the second is FR-BIN-08's "cache read time". Nothing here counts toward NFR-PRF-04, whose rebuild ends before the queue starts. The first runs set the threshold (task #242, ADR-0019).

### 5. One bad file costs one row (NFR-REL-03, NFR-SEC-03)

The supervisor enforces every limit and kills the child when one is passed. No blocks are used unless the message stream is complete **and every block passes `Block::check`**. That check covers what well-formed JSON can still get wrong: page 0, an inverted range, a heading level the `blocks` table refuses, too much text or too many rows. The supervisor also counts the text and the raw stream itself. The failure is stored on the row and shown on that file. It is not retried until the content, the extractor version or a limit that caused it changes, or the user asks; a timeout has its one retry (decision 2).

**Linking no HTTP client does not by itself satisfy NFR-SEC-03**, and architecture §10.2 said it did. The requirement's criterion is that network system calls are unavailable to the child. Memory corruption in a parser can make a system call with no client library present. So the worker states in `Hello` whether the operating system enforces the block:

- **Linux:** a system-call allow-list, applied before the file is opened. It leaves out socket creation, and also `io_uring`, which can open a socket without the socket call. If it cannot be applied, the worker reads nothing.
- **Windows and macOS:** not designed here. The workspace forbids `unsafe`, and whether a safe wrapper gives a no-network child on each is unverified. **`link_only` is not accepted for the P2 gate.** The spike below settles it early, because the owner's PDF demonstration may run on Windows.

**The memory limit is the supervisor's to set, on every platform.** It applies the limit after spawning the child and before writing the request, so the worker holds no path until the limit is in force. The worker then lowers its own as the second barrier.

- **Linux:** `RLIMIT_AS`, soft and hard, set on the child with `prlimit`. The kernel enforces it, and an unprivileged process cannot raise a hard limit again. A cgroup was not chosen, because a desktop app cannot count on having one delegated to it.
- **Windows:** a job object with a memory limit that also ends the child when the app dies.
- **macOS:** no mechanism is named yet.

**All of this is unproven until task #244** (`[P2/impl] extractor sandbox spike: Linux syscall filter and memory cap, Windows job object, macOS sandbox; NFR-SEC-03`; owner rust-core-dev). For each platform it must show a child that tries to open a socket and to pass the memory limit, and is refused both, without `unsafe` in the workspace. Where that is impossible, an ADR rules on the exception. No worker is accepted on a platform before the spike has passed there.

### 6. A binary is never written to (FR-BIN-19)

The worker opens the file read-only and creates no file. `serat-extract` writes only under `.serat/extract/`, at a name made from an enum, integers and hex digits. This is a **review check on every extraction branch**: code-reviewer confirms that no open-for-write, create or rename in the two crates takes a path that came from the vault. The content-hash comparison over a full session stays FR-BIN-19's second half.

### 7. Format order

PDF, CSV, DOCX, XLSX, PPTX, EPUB, EML (RISK-009; owner decision D6). Each is one task behind the same contract. A format not reached by M4 goes to the owner as a scope ruling.

## Consequences

**Positive.** The parser that handles hostile input is alone in its process and its binary. The security code exists once. A format is added, upgraded or withdrawn without touching the others. The rebuild's cost does not change.

**Negative.** Up to seven more executables to build, sign and notarise for each platform. `serat-index` gains a queue and threads. The cache holds document text in plain form, as the index does.

**Risks.** The confinement on Windows and macOS is unproven. The Linux mechanisms are chosen but not yet run. The default limits are guesses until measured. A file over 128 MiB is not extracted. A worker reads its file whole, so four at the memory cap use 2 GiB outside the app's own process.

## Objections recorded

None yet: no teammate has been consulted, because this was written within a single task. Before acceptance, rust-core-dev should answer for decisions 1, 3 and 4 and the confinement, tauri-app-dev for bundling the workers beside the app, and test-engineer for the NFR-PRF-09 unit and the hostile corpus.

## Tested against

**A schema change against the cache.** `INDEX_VERSION` 14 (ADR-0021) rebuilds every index and must not extract anything again. The rebuild deletes three named files, so `.serat/extract/` remains.

**An extractor that arrives later.** Under #232's columns a `.csv` file is `unavailable` until the CSV worker ships. No schema changes on that day, so nothing would rebuild, and the file would stay `unavailable` for good. Decision 4 item 3 was added for this case.

**Not tested: a real document.** The cases that would test the limits and the PDF locators are the owner's largest PDF and a scanned one. rust-core-dev should run both with the first worker.
