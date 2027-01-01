# ADR-0024: Extraction runs one worker binary per format, caches beside the index, and is orchestrated in serat-index

**Status:** proposed (task #235; review by rust-core-dev, tauri-app-dev and test-engineer owed; the supervisor is implemented by #256 and the queue of decision 4 by #260, architecture §7.5) · **Date:** 2026-12-25 · **Serves:** FR-BIN-04, FR-BIN-05, FR-BIN-06, FR-BIN-07, FR-BIN-08, FR-BIN-09, FR-BIN-10, FR-BIN-19, FR-NAV-08, NFR-SEC-03, NFR-REL-03, NFR-PRF-09, US-20, US-21, US-22, US-23
**Honours:** C-02, C-06, ADR-0001 (one writer), ADR-0002 (rebuild, not migrate), ADR-0004 (a child process), ADR-0005 (sidecars), ADR-0011 (which producer may block), ADR-0018 (online-only files)
**Defines:** `contracts/extractor.rs`; amends architecture §2.1, §4.6 and §7
**Amended:** 2026-12-25, Amendment 1 (task #255): the file reaches the worker as bytes on stdin, and a sandbox kill has its own failure kind. It replaces what decisions 5 and 6 say about the worker opening a file. · 2026-12-25, Amendment 2 (task #284): document metadata, block locators per format, the caching of `Encrypted`, and when a version is bumped. · 2026-12-25, Amendment 3 (task #295): cached text is served without a worker and while extraction is off. · 2026-12-25, Amendment 4 (task #311): DOCX sections, heading levels, caps and zip entry names. · 2026-12-25, Amendment 5 (task #316): XLSX ceilings, the budget over all sheets, time-only and East Asian number formats, and (2026-12-31) unique sheet names. · 2026-12-25, Amendment 6 (task #321): PPTX hidden slides, blocks and notes, what is not read, and ceilings. · 2026-12-25, Amendment 7 (task #325): EPUB locators, damaged and skipped spine items, what is not read, and ceilings. · 2026-12-25, Amendment 8 (task #327): EML part numbers, attachments, charsets, what is not read, and ceilings. · 2026-12-31, Amendment 9 (task #258, proposed; the owner has allowed its two packages and its one `unsafe` line): the confinement on Windows, its environment, and the crate that makes the calls. · 2026-12-31, Amendment 10 (task #259, proposed): the confinement on macOS, its limits and its probes.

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

A worker that is not installed means its format has no extractor. That is the `unavailable` state (FR-BIN-10), not an error. A file the cache already answers for is still served (Amendment 3).

### 2. The cache is `.serat/extract/`, keyed by content hash and extractor version

An entry is `v1/<format>-<version>/<first two hex digits>/<hash>.ndjson`, as `cache_entry_path` in the contract computes. Its first line repeats the key. The rest is the worker's own messages.

- **Losing it costs time and nothing else (C-02).** The same bytes and version give the same output.
- **It survives an index rebuild** (FR-BIN-08, US-23). Deleting the whole `.serat/` folder deletes it too, and the files are then extracted again. The glossary defines the index as the database in `.serat/`, so this reading meets FR-BIN-08; the open question below asks product-analyst to confirm it.
- **Writing is atomic:** a temporary file in the same directory, then a rename. An entry that does not parse, does not end in a terminal message or does not name its own key is a miss, is deleted, and is extracted again.
- **A failure that belongs to the file is cached** (`FailureKind::is_cacheable`). Otherwise every rebuild would wait out the time limit again on a file that hangs. A failure that belongs to the moment, such as a file that could not be opened, is not cached. Nor is one that came before the supervisor accepted the worker's `Hello` (Amendment 1 §1).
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
4. Results are applied in groups of at most 500 blocks, and the queue waits for each group to commit before sending the next. A save therefore waits behind one group at most, not behind a 900-page PDF (NFR-PRF-03). **Amended by measurement (task #260):** a group also carries at most 16 KiB of text, and the rows of an earlier run are deleted in groups of the same size. A row count alone did not hold NFR-PRF-03: with four 1,500-block documents being written, 500 blocks of 3 KB each took a save to 504 ms p95 (review of #260). `bench/budget`'s `p2-extraction` reports the figure.
5. Blocks left by an interrupted run are deleted first, in writes of their own and in groups of the same size. The state becomes `extracted` with the last group, in the same transaction. A crash in between leaves `pending`.
6. **Every group carries the content hash and applies only while `notes.hash` equals it.** A late result for changed bytes is discarded.
7. Closing or switching a vault kills the workers. Their rows are still `pending`.

**NFR-PRF-09 measures this path alone.** The unit is one asset, from leaving the queue to the commit of its last group, reported per format in MiB/s, and in pages/s where there are pages. An empty cache and a full cache are separate arms; the second is FR-BIN-08's "cache read time". Nothing here counts toward NFR-PRF-04, whose rebuild ends before the queue starts. The first runs set the threshold (task #242, ADR-0019).

### 5. One bad file costs one row (NFR-REL-03, NFR-SEC-03)

The supervisor enforces every limit and kills the child when one is passed. No blocks are used unless the message stream is complete **and every block passes `Block::check`**. That check covers what well-formed JSON can still get wrong: page 0, an inverted range, a heading level the `blocks` table refuses, too much text or too many rows. The supervisor also counts the text and the raw stream itself. The failure is stored on the row and shown on that file. It is not retried until the content, the extractor version or a limit that caused it changes, or the user asks; a timeout has its one retry (decision 2).

**Linking no HTTP client does not by itself satisfy NFR-SEC-03**, and architecture §10.2 said it did. The requirement's criterion is that network system calls are unavailable to the child. Memory corruption in a parser can make a system call with no client library present. So the worker states in `Hello` whether the operating system enforces the block:

- **Linux:** a system-call allow-list, applied before a byte of the file is sent (Amendment 1). It leaves out socket creation, and also `io_uring`, which can open a socket without the socket call. If it cannot be applied, the worker reads nothing.
- **Windows:** an AppContainer with no capabilities (Amendment 9, proposed; built, its two packages accepted by the owner, its one `unsafe` line allowed on 2027-01-01 and built, and not accepted as a whole until the conditions in its status are met).
- **macOS:** `sandbox-exec` with a deny-by-default profile, and limits the worker sets on itself (Amendment 10, proposed; not built). When this was written, neither macOS nor Windows was designed. The workspace forbids `unsafe`, and whether a safe wrapper gives a no-network child on each is unverified. **`link_only` is not accepted for the P2 gate.** The spike below settles it early, because the owner's PDF demonstration may run on Windows.

**The memory limit is the supervisor's to set, on every platform but macOS** (Amendment 10 §3). It applies the limit after spawning the child and before writing the request, so no input arrives until the limit is in force. The worker then lowers its own as the second barrier.

- **Linux:** `RLIMIT_AS`, soft and hard, set on the child with `prlimit`. The kernel enforces it, and an unprivileged process cannot raise a hard limit again. A cgroup was not chosen, because a desktop app cannot count on having one delegated to it.
- **Windows:** a job object with a memory limit that also ends the child when the app dies. The child is created inside it, so the limit is there before the child runs, and the worker sets none of its own (Amendment 9).
- **macOS:** `RLIMIT_AS`, which the worker sets on itself before it is sent the document, because macOS lets no parent set it on a child (Amendment 10, proposed; not built).

**All of this is unproven until task #244** (`[P2/impl] extractor sandbox spike: Linux syscall filter and memory cap, Windows job object, macOS sandbox; NFR-SEC-03`; owner rust-core-dev). For each platform it must show a child that tries to open a socket and to pass the memory limit, and is refused both, without `unsafe` in the workspace. Where that is impossible, an ADR rules on the exception. No worker is accepted on a platform before the spike has passed there.

### 6. A binary is never written to (FR-BIN-19)

The worker opens no file and creates none (Amendment 1); `serat-extract` opens the vault's file read-only. `serat-extract` writes only under `.serat/extract/`, at a name made from an enum, integers and hex digits. This is a **review check on every extraction branch**: code-reviewer confirms that no open-for-write, create or rename in the two crates takes a path that came from the vault. The content-hash comparison over a full session stays FR-BIN-19's second half.

### 7. Format order

PDF, CSV, DOCX, XLSX, PPTX, EPUB, EML (RISK-009; owner decision D6). Each is one task behind the same contract. A format not reached by M4 goes to the owner as a scope ruling.

## Consequences

**Positive.** The parser that handles hostile input is alone in its process and its binary. The security code exists once. A format is added, upgraded or withdrawn without touching the others. The rebuild's cost does not change.

**Negative.** Up to seven more executables to build, sign and notarise for each platform. `serat-index` gains a queue and threads. The cache holds document text in plain form, as the index does.

**Risks.** The confinement on Windows and macOS is unproven. The Linux mechanisms are tested in the #244 spike, but not under a real parser. The default limits are guesses until measured. A file over 128 MiB is not extracted. A worker reads its file whole, so four at the memory cap use 2 GiB outside the app's own process.

## Objections recorded

None yet: no teammate has been consulted, because this was written within a single task. Before acceptance, rust-core-dev should answer for decisions 1, 3 and 4 and the confinement, tauri-app-dev for bundling the workers beside the app, and test-engineer for the NFR-PRF-09 unit and the hostile corpus.

## Tested against

**A schema change against the cache.** `INDEX_VERSION` 14 (ADR-0021) rebuilds every index and must not extract anything again. The rebuild deletes three named files, so `.serat/extract/` remains.

**An extractor that arrives later.** Under #232's columns a `.csv` file is `unavailable` until the CSV worker ships. No schema changes on that day, so nothing would rebuild, and the file would stay `unavailable` for good. Decision 4 item 3 was added for this case.

**Not tested: a real document.** The cases that would test the limits and the PDF locators are the owner's largest PDF and a scanned one. rust-core-dev should run both with the first worker.

## Amendment 1 (2026-12-25, task #255): the file arrives as bytes on stdin, and a sandbox kill is named

**Status:** proposed, with the ADR it amends · **Serves:** NFR-SEC-03, FR-BIN-07, NFR-REL-03, NFR-PRF-09 · **Honours:** ADR-0004, ADR-0018, C-02
**Source:** findings 1 and 2 of the sandbox spike (`docs/03-design/extraction-sandbox.md`, task #244).

### 1. The supervisor opens the file and sends its bytes

The contract had the worker confine itself and then open `Request::path`. That needs `openat` on the system-call allow-list, and a subverted parser could then read any file of the user's. The spike's list has no `openat`, so a worker built to the old contract would be killed at its first step.

| Option | For | Against |
|---|---|---|
| **Bytes on stdin, through a pipe. Chosen** | The worker opens nothing. Safe `std` on all three platforms. The supervisor decides when the file is sent, so it can wait for the memory limit and the confinement | One more copy of the file |
| The open file as the child's stdin, read-only | No extra copy | The child can read it from the moment it starts, before the memory limit and the confinement are in place. The `Request` then needs another channel. The worker holds the vault's own file, not a stream |
| The open file as a further descriptor, the `Request` on stdin | No extra copy, and the `Request` stays first | `std` passes no further descriptor, so it needs one more platform mechanism on each system, and a second descriptor on the allow-list |
| The path, with Landlock limiting what may be opened | Smallest change | Linux 5.13 or later only, with nothing equivalent settled for Windows or macOS |

**What the copy costs.** A 200 MB file reached the spike's confined child in 145 ms (median) through a pipe and in 80 ms as an inherited file. That is about 65 ms more, or 0.3 ms per MB (20 runs, release build, file in the page cache, shared 4-core container, not the reference machine; `cat` stood in for the supervisor). NFR-PRF-09 measures it, because its unit starts when the asset leaves the queue. If the first measurements show the pipe to be a real share of the time, this comes back here.

**It costs no memory.** The worker holds the whole file under every option, because it must hash the bytes it parses. The supervisor streams the file in pieces and never holds it (NFR-PRF-07). A 200 MB PDF is over `max_input_bytes` (128 MiB) and is `TooLarge` today, whatever the channel. Raising that limit means raising the memory cap with it.

The order, in full:

1. The supervisor opens the file read-only, requires a regular file, and takes its size from the open handle. Over the limit, it stops here and spawns nothing.
2. It spawns the worker, puts the memory limit on it and writes the `Request` line: protocol, `input_bytes`, hash and limits. No path.
3. The worker reads that line, confines itself and sends `Hello`.
4. **The supervisor sends the file only after a `Hello` that names the expected extractor and reports `os`.** On anything else it closes stdin, and nothing is extracted. `link_only` gets the verdict `ConfinementUnavailable`. An unconfined worker is thus never given a document, which was a promise of the worker's and is now the supervisor's to keep.
5. The worker reads to EOF, compares length and hash, and only then parses.

**A failure before an accepted `Hello` is never cached.** A worker that crashes, is killed by its sandbox, hangs or sends a wrong `Hello` before then has not seen the file, so the fault is the installation's. Cached, one broken worker binary would mark every asset of its format as failed until a version bump. `FailureKind::is_cacheable` therefore takes whether the `Hello` was accepted. It does not count bytes sent: an empty file sends none, and its `Malformed` must be cached or it would be tried again at every open. `TooLarge` is the one exception: it is read from the file's size in step 1, and it does belong to the file.

**A file that grows after step 1 is not a failure.** The supervisor sends `input_bytes` and no more. If those bytes match the hash, the result is right for that hash, and the write that added the rest is a change the watcher brings in, whose new hash discards a late result (decision 4 item 6).

The hash check still closes the gap between the containment check and the open (T-07). The read of the vault's file moves into the app's process, which copies the bytes and does not interpret them. Online-only files are refused before the open, as `AssetLocator` already requires (ADR-0018).

### 2. `FailureKind::SandboxViolation`

A worker killed by the sandbox was `Crashed`, the same as a bug in a parser. It now has its own kind, so a file that may be hostile can be told from one that is only awkward.

- It is the supervisor's verdict, read from the exit status (`SIGSYS` on Linux). A worker that reports it itself has broken the protocol.
- **It is cached if it came after an accepted `Hello`, and is not limit-caused.** Other limits would not change it.
- **A change to the allow-list bumps the version of every extractor it could affect.** The kind also covers an honest parser that needs a call the list lacks. Without the bump, the cached verdict would outlive the fix. **A test holds this, not the prose:** it pins a digest of the allow-list beside the extractor versions, and fails when the list changes until both have been looked at. Putting the digest in the cache key was rejected, because any change to the list would then extract every file of every format again, the successes included.
- It does not prove an attack, and the interface must not say so. A sandbox that refuses a call with an error, as is expected on Windows and macOS, never produces it.

`PROTOCOL_VERSION` stays 1, because no worker had spoken the earlier form. The cache record does not change.

### Consequences of the amendment

- The worker's allow-list needs no file call at all, so the spike's list stands as tested.
- The supervisor must write and read at once, and a hung read of the vault's file, on a network drive for instance, now hangs a supervising thread and not the worker. Killing the child does not free that thread. #256 must keep it from blocking the close of a vault.
- #256 owes tests that a worker whose `Hello` is missing, wrong or `link_only` receives no byte of the file, that a failure before an accepted `Hello` writes no cache entry and an empty file's `Malformed` does, that a file that shrinks or is rewritten while it is sent gives `ContentChanged`, and that a failed read by the supervisor gives `Io`.
- #257 owes the test that pins the allow-list digest, since it brings the first extractor version: `a_changed_allow_list_requires_a_look_at_every_extractor_version`, in `serat-extract-worker`, over the release list of each target architecture.

### Objections recorded for the amendment

None yet. rust-core-dev proposed both changes in the spike's findings. It has not read the rule that the file waits for `Hello`, which is new here, and should answer for it in #256.

### Amendment tested against

- **The spike's `read` mode**, which takes its input on stdin under the full allow-list, for the timing above.
- **Not tested:** the order in steps 2 to 4. The spike sends the input without waiting for a `Hello`, and speaks no protocol.

## Amendment 2 (2026-12-25, task #284): document metadata, block locators, `Encrypted`, and versions

**Status:** proposed, with the ADR it amends · **Serves:** FR-BIN-05, FR-BIN-06, FR-BIN-07, FR-BIN-08, FR-NAV-08, NFR-SEC-03, NFR-REL-03 · **Honours:** ADR-0002, ADR-0005, C-01, C-02
**Source:** the review of the PDF worker (task #257). The task cited FR-LNS-05 for "a phrase inside a PDF"; that ID is task parsing, and the requirement meant is FR-NAV-08.

**`contracts/extractor.rs` does not have the `meta` field yet.** `Done` is written out field by field in `serat-extract-worker`, so adding a field to it does not compile there, even an optional one. Section 1 is the specification for the code task named at the end. Sections 2 and 3 describe what the contract already does, and section 4 is a rule for whoever changes it.

### 1. Document metadata: an optional `meta` on `Done`

```rust
// In Done, which stops being Copy:
#[serde(default, skip_serializing_if = "Option::is_none")]
pub meta: Option<DocumentMeta>,

// Every field is Option<String>, with the same serde attributes.
pub struct DocumentMeta { title, author, created, modified }
```

| Field | Form | Ceiling, UTF-8 bytes |
|---|---|---|
| `title` | One line of text | 1,024 |
| `author` | One line of text; several authors joined by `; ` | 512 |
| `created`, `modified` | RFC 3339: `YYYY-MM-DD`, or a date-time in whole seconds with its offset | 25 each |

`page_count` stays where it is, on `Done`. No other field is taken: no requirement reads keywords, subject or producer.

| Format | `title` | `author` | `created` | `modified` |
|---|---|---|---|---|
| PDF | Information dictionary `Title` | `Author` | `CreationDate` | `ModDate` |
| DOCX, XLSX, PPTX | `dc:title` in the core properties | `dc:creator` | `dcterms:created` | `dcterms:modified` |
| EPUB | First `dc:title` of the package | `dc:creator` | `dc:date` | `dcterms:modified` |
| EML | `Subject` | `From` | `Date` | none |
| CSV | none | none | none | none |

**Rules for the worker**

- It reports what the file says and guesses nothing. A date-time with no offset is sent as its day alone, because an assumed offset would be invented. A date that is not at least a whole day is left out.
- Runs of white space and control characters become one space. A control character is one for which `char::is_control` holds, here and in the supervisor's check, so that an honest file cannot become a cached `ProtocolViolation`. After that, the ends are trimmed, and an over-long text is cut at a character boundary. An empty field is left out, and so is a `meta` with no field.
- Metadata that is missing, unreadable or cut never fails the extraction and never sets `truncated`. That flag is about the text, and it would make the entry a miss when the limits change.

**Rules for the supervisor.** `DocumentMeta::check` refuses an empty field, a control character (`char::is_control`), a field over its ceiling and a date not in one of the two forms. It runs where `Block::check` does: on the stream, where a failure is a `ProtocolViolation`, and on a cache entry read back, where it is damage (NFR-SEC-03).

**Why the ceilings are this low.** They are constants, not `Limits`, and it is the terminal line that sets them. `cache.rs` reads only the last 8 KiB of an entry to find that line (`TAIL_BYTES`), and the worker keeps 4 KiB of the stream for `Hello` and it (`STREAM_RESERVE`). With control characters refused, JSON at most doubles a text. So the largest line is about 2 x 1,536 + 50 + 160 bytes, or 3.3 KB, and fits both. The cache header does not carry metadata.

**Where it goes: the cache, and in P2 no further.**

- **No index column yet.** No P2 requirement reads a document's own title, author or dates. Because the cache survives a rebuild, adding them later costs a rebuild and no extraction. When a requirement reads them, they go in nullable columns of `assets` (`doc_title`, `doc_author`, `doc_created`, `doc_modified`).
- **Never in `notes.title`, never in `fields`, never in the sidecar.** The sidecar holds what the user says about a file (ADR-0005). What the file says about itself must not overwrite it or pass for it.
- **The title is not searchable in P2.** FR-NAV-08 asks for extracted text with a locator, and a title in a file's properties has no position a viewer can open. It is also often left over from a template. A title printed on the page is found as page text. Whether users need more is for product-analyst (architecture.md, Open design questions).

It is collected now because a format that starts later must bump its version, and every file of that format is then extracted again.

### 2. Provenance: a locator on every block, and no offsets

**Offsets are ruled out for P2.** FR-NAV-08 needs the document, a snippet and a locator, and FR-BIN-06 opens the viewer at the page. Neither needs an offset.

- An offset into the extracted text is already known to the index, which holds that text. The viewer can find the phrase on the page by searching it.
- An offset into the file means nothing in a compressed stream, and invites a write that FR-BIN-19 forbids.
- Either would change with the extractor version, so nothing may be anchored to it. FR-BIN-15 (P3) needs a more precise anchor and designs its own.

**One grammar, already in the contract** (`Locator`, its `Display` and `FromStr`). A format task implements its row and adds no form:

| Format | Text | What is counted |
|---|---|---|
| PDF | `p:12` | Physical pages from 1, not printed labels |
| CSV | `A1:D50` | Row n is the nth record, header included. A line break inside quotes does not start a row; an empty line is not a record |
| XLSX | `Sales!A1:D50` | The sheet's own rows and columns, empty ones included. The last `!` ends the sheet name |
| PPTX | `s:7` | Slides from 1 in presentation order, hidden ones included. Speaker notes carry their slide's locator |
| DOCX | `sec:3` | Heading paragraphs in body order, empty ones included, those inside a table or text box not; 0 is what comes before the first (Amendment 4, rulings 1 to 3) |
| EPUB | `sec:3` | Spine items from 1, non-linear and unreadable ones included |
| EML | `sec:1` | MIME parts from 1, depth first. The whole message is part 1, multipart containers count, and so do parts that are not read. An attached message (`message/rfc822`) is one part; its inner parts are not counted |

- **What cannot be read still counts**, so a number does not move when a later version reads more.
- **DOCX has no page or paragraph number.** Pages exist only once something lays the file out, and a paragraph number tells a reader nothing. `heading_path` gives the section its name.
- **EPUB is not located by chapter:** a chapter can span several spine items or share one, and the spine is what a reader navigates.
- **EML header text** (subject, sender, recipients, date) is in blocks at `sec:1`. A body is at its own part, which is also `sec:1` when the message has only one.
- Several blocks may share a locator, as a long page does. `blocks.ord` keeps their order.

### 3. `Encrypted` is cached as a failure

It stays as `FailureKind::is_cacheable` has it. The same bytes and the same extractor always need a password, so trying again gives the same answer, and an uncached failure would start a worker for each such file at every open. The whole table:

| Kind | Cached | A miss when the limits change |
|---|---|---|
| `Malformed`, `Encrypted`, `Unsupported`, `SandboxViolation`, `ProtocolViolation` | After an accepted `Hello` | No |
| `Crashed`, `MemoryExceeded` | After an accepted `Hello` | Yes |
| `TimedOut` | After an accepted `Hello` | Yes, and once more under the same limits |
| `TooLarge` | Always | Yes |
| `ContentChanged`, `Io`, `ConfinementUnavailable` | Never | Not applicable |

So `Encrypted` is tried again when the bytes change or when the extractor's version changes, and **not** when the limits change. **A retry at the user's request, which decision 5 also allows, is not built in P2:** no requirement asks for it, and `AssetExtractor::extract` answers from a cached failure for as long as it serves (`CacheHeader::serves`). Removing the password changes the bytes, so that file is extracted without any special rule. A file that opens with an empty password is not `Encrypted`: it is read.

**Supplying a password is not designed and has no requirement.** Caching does not close it off, but it needs a way past the cached failure, and its own decision first: the text of a protected document would lie in plain form in the cache and the index.

### 4. What bumps which version

There are three numbers, and no separate "reader version". The supervisor and the workers are built and shipped together, so `PROTOCOL_VERSION` only has to catch a broken installation.

| Change | `PROTOCOL_VERSION` | `CACHE_RECORD_VERSION` | `EXTRACTOR_VERSIONS` |
|---|---|---|---|
| A new optional field that a reader may ignore without being wrong (`meta`) | No | No: an old entry reads as `None` | No |
| A worker starts to fill that field, or any input could give other output | No | No | **That format only** |
| A new message, enum value or required field; one removed or renamed; a new meaning or order | Yes | Only if entries already written would be refused or misread; then a reader for them ships too | Only formats whose output changes |
| The sandbox's allow-list | No | No | Every format it could affect (Amendment 1 §2) |
| A default in `Limits` | No | No | No: `CacheHeader::serves` handles it |

- "Optional" means `Option` with `#[serde(default)]`, and no `deny_unknown_fields` on a message.
- **For the formats still to come:** each starts at 1 and fills `meta` from its first version, so it bumps nothing. A bump of one format never touches another.
- **PDF goes from 1 to 2** when it starts to send `meta`, because #257 gave version 1 without it.

### Consequences of the amendment

- The code task owed, for the lead to number: **`[P2/impl] Done::meta: DocumentMeta and its check in contracts/extractor.rs, the worker's Summary and the PDF information dictionary; PDF extractor version 2`**, owner rust-core-dev, after #257 and before the CSV worker. It changes `contracts/extractor.rs`, every place that builds a `Done`, the supervisor, the cache reader and `versions.rs`. `serat-core` and the schema do not change.
- It owes these tests: an entry written without `meta` still serves; each ceiling and form that `check` refuses is a `ProtocolViolation` from a worker and a miss from the cache; a terminal line with every field at its ceiling and made of quotes fits `STREAM_RESERVE` and `TAIL_BYTES`; metadata that cannot be read still gives the text.
- The cache holds a little more personal data than the text, an author's name above all. It is under the same clean-up.

### Objections recorded for the amendment

None yet. rust-core-dev should answer for the ceilings and the counting rules, and vue-frontend-dev for finding a phrase on a page without an offset.

### Amendment tested against

- **The compiler.** An optional `meta` was added to `Done` and the two crates checked: `serat-extract-worker` failed with a missing field, which is why the contract is unchanged here.
- **A cache written before the change.** Its `Done` has no `meta`, reads as `None` and still serves.
- **Not tested:** the metadata sources and counting rules for any format, against real files.

## Amendment 3 (2026-12-25, task #295): cached text is served without a worker

**Status:** proposed, with the ADR it amends · **Serves:** FR-BIN-07, FR-BIN-08, FR-BIN-10, NFR-REL-03 · **Honours:** C-02, design goal 5
**Source:** the review of the extraction queue (task #260). The queue asked whether a worker was installed before it asked the cache, and `Off` stopped it with rows still `pending`. After a rebuild, text the user could search before was then missing, although the cache held it.

**Ruling: the cache is asked first, always.** Only a new extraction needs a worker and its confinement. Reading an entry starts no process and parses no document, and it passes the same checks as any cache hit. An entry with text in it was made by a worker that had reported its confinement (Amendment 1).

| Cache | Worker | Result for a `pending` row |
|---|---|---|
| Entry serves | Any: installed, absent, or extraction `Off` | **Served, not extracted again.** The row becomes `extracted`, or `failed` for a cached failure |
| Miss | Installed, confinement works | Extracted |
| Miss | Absent, or no extractor for the type | `unavailable` (decision 1) |
| Miss | Installed, extraction `Off` | Stays `pending`, and is not tried again this session |

- **"Serves" is `CacheHeader::serves`, unchanged**, for this build's extractor version. An entry of an older version, or one shaped by other limits, is a miss with or without a worker.
- **`Off` belongs to new extraction, not to the queue.** The queue still takes every pending row, and rows that arrive later, to the cache. It starts no worker after the first `Off`, and reports `Off` once.
- **Rejected: treat a missing worker as "no text".** It is simpler, but a rebuild would then lose searchable text because of a fault in the installation. C-02 says a rebuild loses nothing.

### Consequences of the amendment

- **#260:** the queue calls `extract` without checking `claims` first, and `ExtractionOutcome::Off` sets that one row aside instead of stopping the queue. The comment on `Off` in `serat-core` and architecture §7.5 say "stop the queue" and change with it. `Extractor::extract` already asks the cache first. `is_idle` returns true as soon as the queue is `Off`; it must wait until every pending row has been offered to the cache, because the cache clean-up runs on it (decision 2). Tests owed: after a rebuild, a cached row is served with the worker absent, and also when an uncached row before it has returned `Off`.
- **#294 and #261:** the status copy is "extraction off; cached documents still searchable". `Off` is known only once a file has needed a worker, so a vault served wholly from the cache does not report it.

### Objections recorded for the amendment

None yet. rust-core-dev should answer for the queue change in #260.

## Amendment 4 (2026-12-25, task #311): DOCX sections, heading levels, caps and zip entry names

**Status:** proposed, with the ADR it amends · **Serves:** FR-BIN-05, FR-BIN-06, NFR-SEC-03 · **Honours:** C-02, ADR-0004, ADR-0019
**Source:** the review of the DOCX worker (task #307), which asked for five points to be ratified. Rulings 1 to 3 together decide what `sec:n` means. Changing any of them later moves locators, so it bumps the DOCX entry of `EXTRACTOR_VERSIONS` (Amendment 2 §4).

1. **The locator is `sec:n`, and an empty heading counts.** Section n begins at the nth heading paragraph, and 0 is what comes before the first. A heading paragraph with no text takes a number, but gets no block and no `heading_path` entry. This is Amendment 2's rule that what cannot be read still counts: a heading that holds only an image must not move its successors if a later version reads images. *Binds:* the worker. The contract already has this form and does not change.

2. **A heading inside a table or a text box begins no section.** Its text stays in the block of that table or box. A table is emitted as rows, which a section cannot start in the middle of, and a text box floats, so its place in the XML is not a place in the reading order. A content control is neither, so a heading inside one does count. Amendment 2 §2 said only "heading paragraphs in body order"; its table row now says this too. *Binds:* the worker, and `extraction-sandbox.md` §Formats, which states it.

3. **Heading levels 7 to 9 become 6, and a style the package does not define is matched by its id.** Word has nine levels; `Block::check` refuses any above 6, as Markdown has no more. Clamping keeps the heading and its section number, where dropping it would lose both. The level is the paragraph's own outline level or else its style's: the style's outline level, then its name (`heading 1` to `heading 9`), then the style it is based on. Some generators write `Heading2` and ship no such style, so an undefined id is read as a name; a defined style is never judged by its id. *Binds:* the worker. The contract's range of 1 to 6 stays.

4. **The caps are constants of the worker, and a cut that can lose text or move a section sets `truncated`.** They bound time and memory inside the sandbox (NFR-SEC-03) and are not in `Limits`, so raising one bumps the DOCX version.

   | Cap | Value | When it is passed |
   |---|---|---|
   | Main document part, inflated | 64 MiB | `truncated`; what was read is kept |
   | Styles and package relationships, inflated | 4 MiB each | `truncated`: headings, or the main part's name, may have been missed |
   | Styles kept | 16,384 | `truncated`, for the same reason |
   | Core properties, inflated | 4 MiB | Nothing is set: metadata never sets the flag (Amendment 2 §1) |
   | XML depth | 256 | `Malformed` |
   | Paragraphs in a block | 50, as `MAX_ROWS_PER_BLOCK` | A new block starts; nothing is lost |
   | `heading_path` entry | 256 bytes, cut at a character boundary | Nothing is set: the heading's own block has its full text |

   *Binds:* the worker, which at the reviewed commit ignores a cut in the styles, the relationships and the number of styles; and `extraction-sandbox.md`, whose DOCX failures paragraph says that every part past 4 MiB gives `truncated`. Both are corrected in #307.

5. **Duplicate, absolute and `..` zip entry names are recorded, not rejected.** The worker looks up only the parts it needs, by exact name, in memory. No entry name becomes a path: the sandbox allows no `openat`, and nothing is unpacked. Such a name is therefore a string that no lookup asks for, and refusing the file would lose honest text for no gain in safety. Of two entries with one name, the last in the central directory is read. The cost is that another program may show the other copy, so a crafted file can be indexed with text its reader does not see. That is accepted, because hidden or white text does the same in a valid file; extracted text is untrusted input wherever it is used. *Binds:* the worker, with a test that pins "last wins", so that an update of the zip library cannot change it unseen; and `extraction-sandbox.md`, which states the rule. **Code that writes a zip entry to disk is outside this ruling** and needs its own.

### Consequences of the amendment

- **#307** owes the `truncated` fix of ruling 4 with a test, the duplicate-name test of ruling 5, and the two sentences in `extraction-sandbox.md`. The DOCX version stays 1, because no build has shipped it.
- XLSX, PPTX and EPUB are zips too. Their tasks may adopt rulings 4 and 5 by citing them; neither applies to them by itself.

### Objections recorded for the amendment

None. code-reviewer accepted rulings 1 to 4 and left 5 open between recording and rejecting. rust-core-dev has not been asked, and should answer for ruling 5 in #307.

### Amendment tested against

- **The worker's source** at the reviewed commit, for rulings 1 to 4, and **the source of `zip` 9.10.1**, the version #307 uses, for "last wins": it collects the central directory into a map by name, where a later entry replaces an earlier one. A worker test in #307 pins this (`of_two_entries_with_one_name_the_last_wins`).
- **Not tested:** nothing was run for this amendment, and no file from a real generator was read.

## Amendment 5 (2026-12-25, task #316): XLSX ceilings, the all-sheets budget and number formats

**Status:** proposed, with the ADR it amends · **Serves:** FR-BIN-05, FR-BIN-06, NFR-SEC-03 · **Honours:** C-02, ADR-0004
**Source:** the review of the XLSX worker (task #314), which asked for four rulings and a confirmation. The locator is not among them: `Sheet!A1:D50` is already in the contract and in Amendment 2 §2.

1. **The ceilings are ratified, as constants of the worker.** They bound time and memory inside the sandbox (NFR-SEC-03) and are not in `Limits`, so changing one bumps the XLSX entry of `EXTRACTOR_VERSIONS` (Amendment 2 §4). XLSX also adopts Amendment 4's rulings 4 and 5 where they concern the package: XML depth, the 4 MiB parts, and entry names. As there, a cut that can lose text or leave a date as a number sets `truncated`.

   | Ceiling | Value | When it is passed |
   |---|---|---|
   | One worksheet, inflated | 64 MiB | `truncated`; the rows read are kept |
   | Shared strings, inflated | 64 MiB, and 1,048,576 strings | `truncated`; a reference to a string not read is an empty cell |
   | Workbook, its relationships and the styles, inflated | 4 MiB each | `truncated` |
   | Sheets | 1,024 | `truncated`; `page_count` still counts them all |
   | Row and column | 1,048,576 and 16,384, Excel's own | `truncated`; the row or cell is left out |
   | One cell | 128 KiB; Excel allows 32,767 characters | `truncated`; the text is cut at a character boundary |
   | Text of one row (`ROW_BYTES`) | 1 MiB | `truncated`; a cell that does not fit is left out |
   | Sheet name | 255 bytes; Excel allows 31 characters | `truncated`; the name is cut |
   | Cell formats, and custom number formats | 65,536 each | `truncated`; later dates stay numbers |

   The row ceiling is there because a cell costs a few bytes and may point at a long shared string: 16,384 references to a 100 KB string would be 1.6 GB. *Binds:* the worker, which at the reviewed commit ignores a custom number format past the 65,536th without setting `truncated`; and `extraction-sandbox.md`, which does not list the last two rows of the table.

2. **All worksheets together inflate to at most 256 MiB.** The budget is spent in the workbook's order. The sheet on which it ends is cut there, later ones give nothing, and the result is `truncated`. The ceiling per part is not enough, because a workbook may name one part as many sheets: 1,024 names for a part of 64 MiB are 64 GiB of inflation from a small file. `max_text_bytes` does not stop that, since padding gives no text, and the wall clock would stop it by killing the worker, which loses the text already read. Reading a shared part only once was the alternative; it does not help against many different parts. The cost is that an honest workbook with more than 256 MiB of sheet XML is searchable only in part. *Binds:* the worker. The budget is a constant like those in ruling 1. The test that names one part 2,000 times stays.

3. **A number in a time-only format is `HH:MM:SS` text if it is under one day, and stays a number otherwise.** `Cell::Date` holds a date or a date-time, and a time alone is neither. Giving it a third form would change the contract for every reader, and adding an invented day would be false. As text, the time can be found as it is read and it sorts correctly. The value is rounded to a whole second first, so one that rounds up to a full day counts as a day. **From one day on, the number is sent as the file writes it, and `truncated` is not set.** Such a value is either a length of time (1.25 under `[h]:mm` is 30 hours) or a date-time whose day the format hides, and the file does not say which. A clock time would silently drop the days. *Binds:* the worker, and whoever builds sheets as data (FR-BIN-14): one column of durations may hold both text and numbers.

4. **The header row needs no ruling; this is confirmed.** Row 1 is an ordinary row in the first block, as with CSV. The file does not say that it is a header, so a flag would be a guess. *Binds:* nothing new.

5. **The East Asian built-in formats, ids 27 to 36 and 50 to 58, are not read as dates.** What these ids show depends on the language of the program that opens the file: a date in one, a time or something else in another. The worker cannot know that language, and a wrong date is worse than a number. The cell stays the number the file holds, and `truncated` is not set, because no text is lost. If the file itself defines one of these ids with a format code, that code decides, as for any custom format. The cost is that some workbooks from Japanese, Chinese and Korean programs show serial numbers where their users see dates. *Binds:* the worker, and `extraction-sandbox.md` §Formats, which must name the ids among what is not read. Reading them later bumps the XLSX version.

6. **The worker gives every sheet of a workbook its own name** (added 2026-12-31, from #363; built in #383 as XLSX version 2). The locator names a sheet by its name alone, and three things can make two names equal: the cut at 255 bytes, the cleaning of control characters and line breaks, and a file that simply repeats a name. Excel allows 31 characters and no repeats, so only a damaged or made-up file does this.
   - **Rule.** After cleaning, cutting and the `Sheet3` form for an empty name, a name that an earlier sheet of the workbook already has gets `~2`, else `~3` and so on: the first that no earlier sheet has been given **and that no sheet of the workbook has as its own name, a later one included.** So `x`, `x`, `x~2` become `x`, `x~3`, `x~2`: a made name never takes a real sheet's. (The ruling first said only "the first that is free"; the code went further, and that is better.) Names that differ only in upper and lower case are two names. The name is shortened at a character boundary so that the whole stays within 255 bytes. The order is the workbook's, so the result is the same each time. A name changed for this reason alone does not set `truncated`, because no text is lost.
   - **The alternative, the sheet's number in the locator, is rejected.** It would change the grammar for every reader and every stored XLSX locator, for files that Excel does not write.
   - **A sheet view (FR-BIN-14) finds the sheet by the locators of the worker's own blocks,** where the cells are too, and never by reading names from the workbook again. A second reader would have to repeat this rule exactly.
   - *Binds:* the worker (`distinct_names` in `crates/serat-extract-worker/src/xlsx.rs`). Version 2 makes text cached by version 1 be extracted again (Amendment 2 §4). *Tests:* `no_two_sheets_get_one_name` beside it, and `every_sheet_has_its_own_name_in_the_locators` through the real worker (`crates/serat-extract/tests/xlsx.rs`).

### Consequences of the amendment

- **#314** owes: `truncated` for custom number formats past the ceiling, with a test; a test that ids 27 to 36 and 50 to 58 stay numbers unless the file defines them; and in `extraction-sandbox.md`, the two ceilings of ruling 1 and the ids of ruling 5. The XLSX version stays 1, because no build has shipped it. (It is 2 since #383, ruling 6.)
- The contract does not change.

### Objections recorded for the amendment

None. Ruling 6 came later and no implementing role has read it yet. code-reviewer proposed rulings 1 to 3 and 5 as they stand, and held that 4 needs none. rust-core-dev has not been asked, and should answer for the two gaps in #314.

### Amendment tested against

- **The worker's source and tests** at the reviewed commit (760f58c), by reading. They cover the budget (`bombs_stop_at_the_caps`) and both sides of the one-day rule (`a_serial_number_is_the_date_excel_shows`).
- **Not tested:** nothing was run for this amendment, and no workbook from a real program was read, East Asian ones included.

## Amendment 6 (2026-12-25, task #321): PPTX hidden slides, blocks and notes, what is not read, and ceilings

**Status:** proposed, with the ADR it amends · **Serves:** FR-BIN-05, FR-BIN-06, NFR-SEC-03 · **Honours:** C-02, ADR-0004
**Source:** the open questions of the PPTX worker (task #320). Ruling 1 changes what that worker does; the others ratify it. Changing any of them after release bumps the PPTX entry of `EXTRACTOR_VERSIONS` (Amendment 2 §4).

1. **A hidden slide is read like any other, and keeps its number.** The worker skipped it. But its author sees it in the editor, XLSX already reads hidden sheets, and a skip that sets no flag would make a failed search look like proof that the phrase is absent. `s:n` is the slide's position in the presentation's list, so hiding a slide moves no locator. It is PowerPoint's own number unless the deck starts its numbering elsewhere (`firstSlideNum`), which is not applied, just as PDF counts pages and not their labels. *Binds:* the worker, and `extraction-sandbox.md` §Formats. Nothing marks the block as hidden, because the contract has no field for it.

2. **A slide gives a title block and a body block, both at `s:n`.** The title is a level-1 `heading`, as the contract's `BlockKind` already says, and it is the body's `heading_path`, so a hit in the body can name its slide. One block would lose that and make no locator finer: a citation leads to the slide either way (FR-BIN-06). A table stays in the body as tab-joined lines, with no `rows` and no row limit of its own; the only split is at 64 KiB. *Binds:* the worker.

3. **Notes end the slide's body block, after a blank line.** A block of their own would need a marker to be of use, and the contract has none: a new block kind bumps `PROTOCOL_VERSION`, and no P2 requirement reads it. The cost is that a hit does not say that the phrase is in the notes and not on the slide. *Binds:* the worker.

4. **Grouped shapes are read, in the slide's own order, and the nesting ceiling is the XML depth of 256** (Amendment 4, ruling 4). Grouping is layout, not meaning. The parser keeps a count and does not recurse, so a second ceiling for groups would protect nothing. Past it the file is `Malformed`, as with DOCX. *Binds:* the worker.

5. **SmartArt, charts, masters, layouts and comments are not read, and `truncated` is not set for them.** The text of masters and layouts is mostly prompts and boilerplate, and would repeat on every slide. Comments are about the deck and not in it, and DOCX leaves them out too. SmartArt and charts do hold text that the reader sees, but in parts of their own, each needing its own reader, order and ceilings; they wait for a later amendment, if a need is shown. Until then a phrase that is only in a diagram is not found. *Binds:* the worker, and `extraction-sandbox.md`, which must name them, since no flag does.

6. **Slide number, date, header and footer placeholders are dropped, on slides and on notes.** They repeat on every slide, so one word in a footer would make the whole deck match. The cost is that text found only in a footer is not found. The same text in an ordinary shape is read. *Binds:* the worker.

7. **The ceilings are ratified, as constants of the worker.** They bound time and memory inside the sandbox (NFR-SEC-03) and are not in `Limits`, so changing one bumps the PPTX version. PPTX also adopts Amendment 4's rulings 4 and 5 where they concern the package: XML depth, the 4 MiB parts, the `heading_path` cut, and entry names.

   | Ceiling | Value | When it is passed |
   |---|---|---|
   | Slides | 10,000 | `truncated`; `page_count` still counts them all |
   | Text of one slide: title, body and notes | 1 MiB | `truncated`; the text is cut at a character boundary |
   | `ppt/presentation.xml`, and each relationships part, inflated | 4 MiB each | `truncated` |
   | One slide or notes part, inflated | 64 MiB | `truncated`; what was read is kept |
   | All slides, their relationships and notes, inflated | 256 MiB together | `truncated`; later slides give nothing |
   | Core properties, inflated | 4 MiB | Nothing is set: metadata never sets the flag (Amendment 2 §1) |

   The ceiling over all slides is there for the reason in Amendment 5, ruling 2: a deck may name one part as many slides. Hidden slides now spend from it like the rest. *Binds:* the worker.

8. **Metadata is that of DOCX.** Title, author and dates come from the core properties, under the forms and ceilings of Amendment 2 §1, and `page_count` is the number of slides listed, hidden ones included. *Binds:* nothing new.

### Consequences of the amendment

- **#320** owes: hidden slides read, notes included, with its test and the module's comment changed to match; a test that groups nested past the XML depth are `Malformed`; and in `extraction-sandbox.md`, the hidden slide moved from what is not read to what is. The PPTX version stays 1, because no build has shipped it.
- The contract does not change.

### Objections recorded for the amendment

None. rust-core-dev has not been asked about ruling 1, which reverses the worker's choice, and should answer for it in #320.

### Amendment tested against

- **The worker's source and tests** at 989fe4e, by reading. They cover the order of blocks, groups, notes and dropped placeholders (`a_deck_is_a_title_and_a_block_for_each_slide`, which also pins the skip that ruling 1 reverses) and the ceilings (`bombs_stop_at_the_caps`, `ten_thousand_slides_are_read_and_no_more`).
- **Not tested:** nothing was run for this amendment, and no deck from a real program was read.

## Amendment 7 (2026-12-25, task #325): EPUB locators, damaged and skipped spine items, what is not read, and ceilings

**Status:** proposed, with the ADR it amends · **Serves:** FR-BIN-05, FR-BIN-06, NFR-SEC-03 · **Honours:** C-02, ADR-0004
**Source:** the open questions of the EPUB worker (task #323). Ruling 6 and one point of ruling 5 change what that worker does; the others ratify it. Changing any of them after release bumps the EPUB entry of `EXTRACTOR_VERSIONS` (Amendment 2 §4).

1. **The locator stays `sec:n`, the item's position in the spine from 1.** Amendment 2 §2 already says so. The number is a heading in DOCX and a file in EPUB, but no consumer can mix them up: a locator is read with its file's format, as `Locator::is_valid_for` does, and `heading_path` gives the name to show. A form of its own would change the contract and tell a viewer nothing new. *Binds:* the doc comment of `Locator::Section`, which now says that the headings in an item are not counted; and whoever words a citation, since "section 3" is wrong for an EPUB.

2. **A `linear="no"` item is read like any other, and keeps its number.** It is in the book and a reader can open it, often as notes or answers. Leaving it out unflagged would make a failed search look like an absence, as with hidden slides (Amendment 6, ruling 1). *Binds:* the worker.

3. **A spine item that is encrypted, not XHTML, or missing is skipped, keeps its number and sets `truncated`.** The spine says that it is part of the text, so its absence must show. Nothing is decrypted, and manifest fallbacks are not followed. *Binds:* the worker.

4. **Footnotes, asides, nested sections and fixed-layout pages are read as plain flow, where they stand in the file.** `epub:type` is optional and unevenly used, and the contract has no field for it. The cost is that a note is in the same block as the text around it, and that a fixed-layout page is in file order, which may not be the order seen. *Binds:* the worker.

5. **SVG, MathML and `nav` elements inside an item are not read, and `truncated` is not set for them.** The flag says that text of a kind the worker reads is missing from this file; a kind that it never reads is named in `extraction-sandbox.md` instead, as with SmartArt (Amendment 6, ruling 5). A `nav` repeats the headings. MathML and SVG text are a real loss: a formula or a label is not found. But MathML joined as plain text turns x² into `x2`, and a flag on every book with a formula would say little. **The navigation document is not skipped as a whole when the spine lists it:** it is read like any other item, without its `nav` elements. It may be an ordinary page, and in a book of one file it may be all of the text, which the worker would lose with no flag. *Binds:* the worker, and `extraction-sandbox.md` §EPUB.

6. **A damaged spine item costs that item and not the book.** The worker failed the whole file. An EPUB holds many separate XHTML files, often edited by hand, and one stray `&` should not hide the other chapters.
   - **What counts as damage:** XML that does not parse, an internal DTD subset, an entity that is neither XML's nor HTML's, nesting past the XML depth, UTF-16, and an entry that cannot be inflated. Reading that item stops there. The text before that point is kept, as at a ceiling, `truncated` is set, and the next item is read.
   - **An internal DTD subset is never processed,** so its entities can neither expand nor fetch anything. It comes before the text, so such an item gives none.
   - **An item that fails spends what it inflated from the 256 MiB of ruling 9.** The reader does not charge the budget when it returns an error. That was harmless while an error ended the file. Now a spine that names one broken 4 MiB item 10,000 times would inflate 40 GB.
   - **A book that gives no block at all because of its items is a failure.** It is `Encrypted` if any item was encrypted, so that a book under DRM is not shown as read and empty; or else it has the kind of its first damaged item. A book with neither, such as one of pictures only, is extracted with no blocks.
   - **The container, the package document and `encryption.xml` still fail the file.** Without the first two there is no spine, and without the third the worker cannot tell text from ciphertext.
   - **An external DOCTYPE is passed over and never fetched, and HTML's named entities are decoded.** Both are ordinary in EPUB 2, and the entity table is fixed in the worker, so neither lets a file expand anything.

   *Binds:* the worker, and `extraction-sandbox.md` §EPUB. DOCX, XLSX and PPTX keep their own rule, by which a broken part fails the file.

7. **`dc:language` and `dc:identifier` are not sent, and `page_count` is `None`.** No requirement reads a language or an ISBN, and Amendment 2 §1 takes no field without one. A count of spine items would be shown as pages, which it is not. Adding an optional field later bumps the EPUB version and not the protocol; the cost is that EPUB files are then extracted again. *Binds:* nothing new: the contract and its generated types do not change.

8. **An item gives a `heading` block for each heading and a `para` block for the text up to the next one, all at the item's `sec:n`.** This is the shape of DOCX and PPTX. One block for each item would lose `heading_path`, which matters more here because one item can hold several chapters. In an item with no heading, the item's `<title>` is the path and not a block. *Binds:* the worker.

9. **The ceilings are ratified, as constants of the worker.** They bound time and memory inside the sandbox (NFR-SEC-03) and are not in `Limits`, so **changing one bumps the EPUB version**. EPUB also adopts Amendment 4's ruling 5 on entry names, and its `heading_path` cut.

   | Ceiling | Value | When it is passed |
   |---|---|---|
   | Spine items | 10,000 | `truncated`; later items are not read |
   | One XHTML item, inflated | 4 MiB | `truncated`; what was read is kept |
   | All items, inflated | 256 MiB together | `truncated`; later items give nothing |
   | Container, package document and `encryption.xml`, inflated | 4 MiB each | `truncated` |
   | XML depth | 256 | In an item, damage under ruling 6; in the other three, `Malformed` |

   An item has 4 MiB where a DOCX part has 64, because a book is split into many files. The ceiling over all items is there for the reason in Amendment 5, ruling 2. *Binds:* the worker.

### Consequences of the amendment

- **#323** owes, in the worker: ruling 6, with the budget charged on every way out of the XML reader, and the navigation document of ruling 5.
- It owes these tests: a damaged item between two good ones, for each kind of damage; a broken item named many times, which stops at the budget; a book whose items are all encrypted; and a navigation document with text outside its `nav`. The case `<html><body>cut short` in `a_binary_or_broken_item_is_malformed` now gives its text, `truncated`.
- It owes, in `extraction-sandbox.md` §EPUB, which exists only on its branch: under **Skipped**, the `nav` element alone and not the navigation document; under **Failures**, the item's damage apart from the file's, and the book with no block. The EPUB version stays 1, because no build has shipped it.
- The contract changes in one doc comment, and no type changes.

### Objections recorded for the amendment

None. rust-core-dev has not been asked about rulings 5 and 6, which reverse the worker's choices, and should answer for them in #323.

### Amendment tested against

- **The worker's source and tests** at 4d70ef0, by reading. They cover the skipped items and the order of blocks (`a_book_is_read_in_spine_order`), the ceilings (`bombs_stop_at_the_caps`, `ten_thousand_items_are_read_and_no_more`) and the whole-file failures that ruling 6 replaces (`a_declared_or_unknown_entity_is_malformed`, `a_binary_or_broken_item_is_malformed`).
- **Not tested:** nothing was run for this amendment, and no book from a real publisher was read.

## Amendment 8 (2026-12-25, task #327): EML part numbers, attachments, charsets, what is not read, and ceilings

**Status:** proposed, with the ADR it amends · **Serves:** FR-BIN-05, FR-BIN-06, NFR-SEC-03 · **Honours:** C-02, ADR-0004
**Source:** the open questions of the EML worker (task #324). Rulings 3, 7, 9 and 10 each change something that worker does; the others ratify it. Changing any of them after release bumps the EML entry of `EXTRACTOR_VERSIONS` (Amendment 2 §4).

1. **The locator is `sec:n`, the MIME part in document order, depth first, from 1.** Amendment 2 §2 already says so. The message is part 1, and containers and parts that are not read take numbers too. An attached message is one part: whatever is inside it, its own attachments included, is located at that part's number. An attachment's block takes no number of its own; it is at the number of the part it names. *Binds:* the doc comment of `Locator::Section`, which now says this; and whoever words a citation, since "section 3" is wrong for an email.

2. **One level of attached message is read; a message attached to that one is skipped and sets `truncated`.** The flag keeps the loss visible, and every deeper level would share one locator, so a hit there would say less and less about where it is. Reading a second level needs only a version bump, if a need is shown. *Binds:* the worker.

3. **Each attachment gives a `para` block of its own at its part's number, and is never decoded.** Decoding would put a second format's parser in this worker, against decision 1.
   - **The text is `Attachment: <name> (<type>, <n> bytes)`.** The name is as decoded, on one line, or `(no name)`. The index's tokenizer splits at punctuation, so `plan_q3.pdf` is found by the whole name or by any word of it. The size is reckoned from the encoded body, so it is approximate. A name is text and never a path.
   - **Every part that has a name gives this block, even when its text is read,** before that text. The worker omits it for a named inline text part and for an attached message that it reads, and some mailers send an attached `notes.txt` inline. The text would be found and the file name would not. A message skipped under ruling 2 gives the block too if it is named or marked as an attachment.
   - Attachments are listed even in a form of the message that is not itself read (ruling 7).

   *Binds:* the worker, and `extraction-sandbox.md` §EML.

4. **`Subject`, `From` and `Date` are the title, author and creation date; `To`, `Cc` and `Message-ID` are text only.** That text, with `From` and `Date`, is the block after the subject at `sec:1`, so recipients are searchable without a new field, and no requirement reads one (Amendment 2 §1). `Message-ID` stays because it is the one exact handle on a message. `Bcc` is left out: it is in the sender's copy alone, and a snippet or citation could disclose it; the cost is that searching for such a recipient finds nothing. `author` is `From` as written: several senders stay separated by commas and not by `; `, because splitting them needs an address parser. *Binds:* the worker. The contract does not grow.

5. **Signed content is read and the signature is not checked; encrypted content is not read and sets `truncated`.** This covers `multipart/signed`, `multipart/encrypted` and `application/pkcs7-mime`. The last can also hold content that is signed and not encrypted. It is skipped and flagged alike, because reading it needs an ASN.1 parser. Such a message is still extracted and not `Encrypted`, since its header is readable. PGP armour inside a plain-text body is read as the text it is. *Binds:* the worker.

6. **`text/calendar` parts and unnamed inline images are not read, and `truncated` is not set for them.** They are kinds the worker never reads, so the document names them and no flag does (Amendment 7, ruling 5). An invitation usually repeats its summary in the subject and the body, and `DTSTART` is a form nobody searches for. The cost is that a message that is only a calendar part is found by its header alone. A named one is listed under ruling 3. *Binds:* the worker, and `extraction-sandbox.md` §EML, which names them.

7. **Of a `multipart/alternative` the plain text is read, or the HTML if the plain text is blank.** Both are meant to say the same, and reading both would double every hit. **Blank is judged on the decoded text.** The worker judges the encoded body, so a base64 part that holds only a line break counts as text, and the HTML is lost with no flag. The remaining cost is a plain part that says only "view this in HTML": the HTML is then not found, and telling such a stub from a short message would be a guess. *Binds:* the worker.

8. **Quoted replies are kept in full.** The index wants the words, and the quoted message may be nowhere else in the vault. Where a quote starts depends on the mailer and its language, so a trim would sometimes remove the author's own text, with no flag. The cost is that a phrase from a long thread matches each saved reply. *Binds:* the worker.

9. **Bytes that cannot be decoded become replacement characters and set `truncated`; an unknown charset alone does not.** An unknown charset is read as UTF-8. If every byte decodes, nothing is known to be lost, and a flag on a wrong label would say little. **UTF-7 is never decoded, and its label always sets `truncated`.** The worker treats it as any unknown charset, but UTF-7 is all ASCII, so accented words come out as `+AOk-` with no error to notice. Its plain ASCII words are still read. Text with no label, or labelled `us-ascii`, is UTF-8 or else windows-1252, with no flag. *Binds:* the worker, and `extraction-sandbox.md` §EML.

10. **The ceilings are ratified, as constants of the worker.** They bound time and memory inside the sandbox (NFR-SEC-03) and are not in `Limits`, so **changing one bumps the EML version**.

    | Ceiling | Value | When it is passed |
    |---|---|---|
    | Parts, those of an attached message included | 1,000 | `truncated`; later parts are not read |
    | One part's body, decoded | 16 MiB | `truncated`; what was decoded is kept |
    | All bodies, decoded | 64 MiB together | `truncated`; later bodies give nothing |
    | One header block | 1 MiB | `truncated`; later lines are dropped |
    | One header line | 64 KiB | `truncated`; the line is cut |
    | Parameters of one header field | 64 | `truncated`; later ones are dropped |
    | An attachment's name | 1,024 bytes | `truncated`; cut at a character boundary |
    | MIME depth, the message being 1 | 8 | `truncated`; a container at that depth is not opened |
    | `heading_path` entry | 256 bytes | Nothing is set (Amendment 4, ruling 4) |

    - **Body lines have no ceiling.** They are slices of an input already in memory, which `Limits::max_input_bytes` holds to 128 MiB.
    - **An attached message that is not transfer-encoded does not spend from the two body ceilings; its parts do.** Nothing is decoded to open it. The worker cuts it at 16 MiB, so a forwarded message with a 20 MiB PDF loses every part after the PDF. One in base64 or quoted-printable, which RFC 2046 forbids and some mailers send, is decoded and does spend. One in any other encoding is skipped with `truncated`, as a text part is.
    - The two rows on parameters and names are new: the worker cuts there without setting the flag.

    *Binds:* the worker, and `extraction-sandbox.md` §EML.

### Consequences of the amendment

- **#324** owes, in the worker: the attachment block for every named part (ruling 3); blankness judged after decoding (7); the flag for UTF-7 (9); the attached message outside the body ceilings, its unknown encodings skipped, and the flag for cut names and parameters (10).
- It owes a test for each of these: a named inline text part and a named attached message; a blank plain part in base64 beside HTML; a UTF-7 body; an attached message over 16 MiB with a part after its large one; and an attached message in an unknown encoding.
- It owes the same points in `extraction-sandbox.md` §EML, which exists only on its branch. The EML version stays 1, because no build has shipped it.
- The contract changes in one doc comment, and no type changes.

### Objections recorded for the amendment

None. rust-core-dev has not been asked about rulings 3, 7, 9 and 10, which change the worker, and should answer for them in #324.

### Amendment tested against

- **The worker's source and tests** at fc1d5b2, by reading. They cover the numbering (`the_fixture_is_read_part_by_part`), signed and encrypted parts, the unknown charset, and the ceilings on parts, nesting, headers and decoded bodies. The gaps in rulings 3, 7, 9 and 10 were found in the source, and no test there covers them.
- **The index's tokenizer** in `schema/001_init.sql` (`unicode61`), for the file names of ruling 3, by reading.
- **Not tested:** nothing was run for this amendment, and no message from a real mailer was read.

## Amendment 9 (2026-12-31, task #258): the confinement on Windows

**Status: proposed; its two packages are accepted** (the owner, 2026-12-31: `win-custody` 0.1.7 and `windows-service` 0.8.1, for this sandbox only; §3) **and its one `unsafe` line is allowed** (the owner, 2027-01-01; §4, *The proposal*). The amendment as a whole is accepted when these are there too: a green hosted Windows run of the probes on the merged head, the service check of §5 included, which decision 5 requires (**green at 9035168**, which holds main 1394faf; ci runs it again on what is merged); that check's `detail` shown in the app, which #386 does; a way to keep dumps from being saved, which is the one `unsafe` line of *The proposal*, with its tests (**allowed, built, shown in a hosted run at 9035168, and approved in review there**); and the desktop session (#375), for the two blockers of §4, **which is still owed**. Until then no Windows release may extract. The code may merge before that · **Serves:** NFR-SEC-03, NFR-SEC-07, FR-BIN-07, NFR-REL-03 · **Honours:** ADR-0004, C-02, design goal 5

**The switch, until it is accepted.** A build starts no worker on Windows unless the Cargo feature `windows-workers` of `serat-extract` is on, and it is off by default. Without it the path for extraction that is off answers: nothing is started, no profile is made, nothing is written outside the vault's `.serat`, and cached text is still served. Only the hosted Windows tests and the desktop check (#375) turn it on; there is no setting and no environment variable. A release build with it does not compile, and a test reads every manifest and fails if one names it. The switch is removed when this amendment is accepted, and it must be in before #262 ships workers on Windows. **The guard that stops such a release build, the `compile_error!` in `crates/serat-extract/src/windows.rs`, stays until a Windows release is to read documents,** which is after the desktop session (#375). Merging #258 does not touch it.

**Context.** Decision 5 left Windows undesigned. rust-core-dev built it on the #258 branch (`crates/serat-extract/src/windows.rs`; the worker's half is `sandbox/windows.rs` in `crates/serat-extract-worker`). The workspace forbids `unsafe`, so the Win32 calls come from a crate.

### 1. The mechanism

- **An AppContainer with no capabilities** refuses the network, and every file, registry key and object that does not grant this container or `ALL APPLICATION PACKAGES`.
- **A job object the worker is created inside**: one process, a commit limit, and an end when the job's handle closes, which the app's death causes.
- **A handle list** with the worker's stdin, stdout and a null stderr. There is no console.
- **The worker is created suspended.** It is resumed only once its token says that it is in a container and has no network capability. It then asks the same of its own token before it sends `Hello`, so a supervisor that skipped the confinement is told `ConfinementUnavailable`.
- **The container's own folder is made read-only to it,** because Windows would let it write there and a worker writes no file (contract rule 3).
- **Any step that fails refuses the worker.** There is no weaker fallback.

**No `CreateRestrictedToken`.** The spike's table had one beside the AppContainer. It is dropped: the container's token already runs at low integrity and is already refused what is not granted to the container, and win-custody cannot give one process both. A restricted token alone does not block the network.

### 2. The environment: two variables are allowed

Contract rule 5 asked for an empty environment. Windows does not create a process in an AppContainer without `SystemRoot` and `LOCALAPPDATA` (error 203, reported by rust-core-dev). **Both are allowed, on Windows only, and nothing else is.**

- What rule 5 protects is kept: no `PATH`, no secret in a variable, and nothing that changes the output.
- `SystemRoot` says nothing about the user. `LOCALAPPDATA` contains the account name, so a subverted worker can learn it. It has no network to send it over, and could only write it into the text of the file it is reading.
- A worker reads no environment variable. A third name needs an amendment.

### 3. The crate: `win-custody`, pinned to 0.1.7

**Accepted by the owner on 2026-12-31, with `windows-service` 0.8.1 (§5).** The question was: "May Serat use the packages `win-custody` and `windows-service` for the Windows document sandbox?" The answer: "Allow both packages". It covers these two versions, for this sandbox and nothing else. A newer version is read again before it is taken (*Upkeep* below), and another use of either package is a new question. It does not answer the question about the `unsafe` line, which the owner answered separately on 2027-01-01 (§4, *The proposal*).

| Option | Ruling |
|---|---|
| `windows-sys` with an `unsafe` exception | **Rejected** while a safe wrapper serves. It would be the first `unsafe` in the workspace, in the sandbox. |
| `win32job` | **Not enough.** Job objects only. |
| `rappct` | **Not evaluated** for this amendment. It covers the AppContainer, and is the first place to look if win-custody has to go. |
| `win-custody` | **Accepted** (the owner, 2026-12-31). One crate gives all of §1 behind a safe API, and depends on `windows-sys` alone, which is in the tree already. |

**What speaks against it,** written for the owner's decision and still true. It is a personal project of one maintainer, first published on 2026-10-05, with eight versions by 2026-12-20. Until 0.1.4 a child could outlive its job (GHSA-4cxw-9fpf-wwmp); it was fixed and published openly. Its source has about 5,900 lines and about 180 lines that mention `unsafe`, which the workspace's own lint does not see. A fault in it is a fault in the sandbox.

**Upkeep, which is part of accepting it:**

- **The pin is exact** (`=0.1.7`; for `windows-service`, `=0.8.1`), and every upgrade is read as a diff before it is taken. The reviewer looks at the container, the job, the handle list and the token checks.
- **The pin must not go stale.** The project gives security fixes to its newest version only. So each release is looked at when it appears, and taken or declined with a reason.
- **Its GitHub advisories are watched by hand.** `cargo deny` reads RustSec, and the project says that some of its advisories are published on GitHub alone. A green `cargo deny` is therefore not proof that there is none.
- rust-core-dev does this, and release-engineer checks it before each release.
- **The way out:** the crate is used in two files, behind `Spawner` and `confine`. If it is abandoned, extraction on Windows is turned off or the crate is replaced. Nothing else changes.

### 4. What is not covered

- **What `ALL APPLICATION PACKAGES` may read stays readable**: the Windows and Program Files folders, and any file or key that grants it. A Less Privileged AppContainer would refuse most of that, and win-custody does not offer one.
- **There is no system-call filter.** The worker can call any Win32 function its token allows, so the kernel's surface is wider than under Linux's allow-list.
- **A refusal is an error and not a kill**, so `SandboxViolation` never appears on Windows (Amendment 1 §2).
- **An access rule stays behind.** Where the app is not under Program Files, the supervisor grants the container read and execute on each worker's file, and nothing removes the rule but the file's removal. The container's profile also stays until something deletes it; the uninstaller owes that (#262).

**Four things nobody has tested, and what each one holds up** (ruled 2026-12-31 on rust-core-dev's list):

| Untested | Ruling | What closes it |
|---|---|---|
| **An account without administrator rights.** Every run so far was elevated. | **Blocks.** Serat is meant to run without elevation, so almost every user is the untested case. Creating the container, writing the access rules and granting the worker's file may each need a right that an administrator has. The expected failure is safe (extraction off, with the reason), but that is not known either. | Under a standard account that never had the container: all the probes pass, and one document of each format is extracted. Once with the workers under Program Files and once in a folder of the user's. |
| **Whether a crash report or dump of an aborted worker holds document text.** A worker that passes its memory limit aborts by design, so a hostile file can cause this at will. | **Blocks.** A report may be sent to Microsoft, depending on the user's settings. Document text would then leave the machine through a worker that is meant to have no way out. | Each worker runs in an error mode that keeps dumps from being saved (built), and a crash with full dumps switched on then leaves no dump, no report and no event: on a hosted runner (shown, last in run 53184780846), and once on a desktop Windows. The desktop also looks at reports by themselves, which no hosted run could show. *The ruling on crash dumps* below has the arms. |
| **Whether one worker can read or change another's memory.** All workers share one container and up to four run at once. | **Recorded risk for P2. Assume that it can.** It needs a subverted worker. With no network, the most it can do is put one document's text into another's cache entry, falsify that entry, or end the other worker so that its file is remembered as failed. All of it stays on the machine and goes away with `.serat/` (C-02). **It blocks FR-AIX-09 in P4:** text from a folder excluded from AI could reach a provider under another file's name. | One container per running worker, or a probe showing that Windows refuses the access. |
| **What a container may write in its own registry area.** | **Recorded risk. Assume that it can write there.** A subverted worker could leave text for a later worker to find, or leave it behind outside the vault. Nothing in Serat reads it. | A probe. If the write succeeds, the area is closed as the container's folder is, or deleted with the profile. #262 removes it at uninstall in either case. |

One session on a desktop Windows with a standard account can close both blockers (#375).

**Seen on hosted runners:** with full dumps switched on for the program, the confined worker's crash leaves a dump that holds the document text. Without any dump setting of ours, an unconfined crash and a confined abort still left a small one with the text in it (*The second run* below). Whether Windows also makes a report is not shown, and the second blocker stays open.

**The ruling on crash dumps** (2026-12-31, task #258; points 2 to 4 replaced the same day)

*What was wrong.* The first version asked a desktop at its default settings to show two things: an unconfined crash that leaves a dump, as the control, and an event 1001 for the confined one. Neither is in Serat's hands. On the hosted runner neither crash wrote event 1001 (job 163767888444). The architect recalls that at default settings Windows keeps a dump only when Microsoft's server asks for one. The session could have ended without an answer every time. That requirement is withdrawn. The goal of point 2 is not.

1. **Serat changes no dump setting of the machine,** and a machine where somebody switched dumps on blocks nothing. The first version also accepted such a dump of a worker as a recorded risk. *Replaced:* the error mode of *The proposal* stops it too, for the workers and for nothing else, so nothing is left to accept once that is built. Until then the risk stands: the dump goes to the folder that the setting names, outside the vault, and deleting `.serat/` does not remove it.
2. **At default settings, Windows must make no dump of a worker's memory, on disk or in a report.** The test is "no dump" and not "no marker in the dump", because a small dump holds the stack, and a parser's stack may hold document text. This is unchanged.
3. **Serat brings this about itself and does not rely on what Windows does by default.** Before a worker is sent a byte of a document, it is in an error mode that keeps dumps from being saved. If that cannot be done, no worker runs. The owner allowed the line this takes on 2027-01-01, and it is built (*The proposal*). Whether it also keeps Windows from making a report is open.
4. **It is shown under the strictest setting and not under the default one:** full dumps switched on for the program (`LocalDumps`, `DumpType` 2). There the control works every time, because an unconfined crash leaves a full dump and an event 1000. The measure holds if the worker's crash then leaves no dump, no report and **no event 1000**, which is Windows' own record that it handled a crash. That a default Windows then makes none either is an inference: what is not started with every dump switched on is not started with fewer. *Corrected after the hosted runs:* this holds for a measure that passes. It says nothing about one that fails, because `LocalDumps` and Windows' own reports are two mechanisms (*The proposal* below). *Corrected again after run 52906630469:* the inference alone no longer closes the blocker, because an abort under the error mode still leaves an empty file in Windows' own error-reporting folder. The desktop session looks at reports as well.

**Would "neither crash leaves a dump at default settings" have been enough? No.** It would say that this machine kept nothing that day. A report may be sent and deleted before anyone looks, and what is asked for can change on Microsoft's side.

**The candidates.** What each stops is recalled from memory unless it says *measured*. Microsoft's documentation could not be reached.

| Mechanism | What it stops | Without `unsafe`? | Ruling |
|---|---|---|---|
| Exclusion by file name (`WerAddExcludedApplication`: a value under `ExcludedApplications` in the user's own registry, which needs no administrator) | Any report, from memory; no hosted run could show it. *Measured:* not a saved dump, neither for the current user (runs 52902763644 and 52906630469) nor for all users (runs 52905024745 and 52906630469). | Yes, by writing the value with a registry crate. The supervisor writes it, not the installer. | **Candidate A.** A worker in its container is not expected to be able to undo it. |
| Error mode with `SEM_NOGPFAULTERRORBOX`, set in the worker's process | *Measured:* saved dumps, for an abort and for a stack overflow (runs 52905024745 and 52906630469). Probably any report too, which is not shown. The first sign of it: in job 163743944741 the probe was started with an inherited mode that was not cleared, and with full dumps on, neither crash left a dump or an event. With the mode cleared, both left both. Later runs of the job inherited 0x8003, which has this flag, and 0x1, which has not. | No, or through one small crate that nobody has updated since October 2025 (*The proposal* below). | **Candidate B.** One function with one call that takes and returns a number. A worker that is already subverted could undo it. That is accepted: its author gains nothing from a dump on the user's machine. |
| `JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION` | *Measured:* not `LocalDumps`, for an abort. An abort in Rust on Windows is a fast fail, which probably goes past the place where this flag is looked at. | Yes, and it is set | **Kept, and not a control.** |
| `WerSetFlags` with `WER_FAULT_REPORTING_FLAG_NOHEAP` | The heap in a report. The stack stays. | No | **Rejected.** |
| A path of our own that ends the process first (exception filter, panic hook, `try_reserve`) | Rust panics, which are caught already, and some of our own allocations. Not a fast fail. | Partly | **Rejected as a control.** |
| A `LocalDumps` key for each worker | Nothing: it only makes dumps smaller | Yes, but needs an administrator | **Rejected.** It changes the machine's dump setting. |

**A hosted run chooses, before any product code.** It needs none: the script can set the mode it hands on, and the registry value. The job is `windows-machine-checks`, with full dumps on for `probe.exe` throughout. Each arm crashes twice, once by the abort and once by a stack overflow, because an ordinary fault takes another way through Windows than a fast fail.

| Arm | Confined | Error mode handed on | Name excluded | Must be |
|---|---|---|---|---|
| Control, first and last | no | 0 | no | dump with the marker, and event 1000; else the run counts for nothing |
| Today's worker | yes | 0 | no | recorded |
| A | yes | 0 | yes | recorded |
| B | yes | 0x3 | no | recorded |

- **A leaves no dump, no report and no event 1000, for both crashes:** A is built. It needs no `unsafe`.
- **Only B does:** B is built. The rule against `unsafe` is then relaxed for one function of `serat-extract-worker`, by an amendment that names it. It would be the first in the workspace, so nothing is built before the owner's yes. That yes came on 2027-01-01 (*The proposal*).
- **Neither does:** nothing is built, extraction on Windows stays off, and it comes back here.

**After it is built,** the same arms run with the real mechanism in place of the script's. The worker arm is then asserted, in this job. A further test shows that a worker is refused when the measure cannot be applied (built: `a_mode_that_does_not_hold_refuses` in `sandbox/windows.rs`; it runs on the Windows job). The control stays asserted, so that a runner that stops making dumps cannot pass as a success. It is repeated when the measurements of §5 are.

**What the desktop session still shows (#375).** It is needed for the account without administrator rights in any case. For crashes it does this and no more:

- with the measure in place and full dumps switched on by the script for the probe's name, the unconfined crash leaves its dump and event 1000, and the confined one leaves no dump, no report and no event 1000;
- the Windows version and build, the report settings and whether a `LocalDumps` key exists are printed. They are information, and they decide nothing;
- **the reports, by themselves** (added after run 52906630469), with `LocalDumps` off for the probe and its parent key as it was found. Each way to crash has its own control and its own verdict:

| Crash | Control | Judged |
|---|---|---|
| Abort | the unconfined probe, mode 0 | the confined probe, started with mode 0, which sets its mode in `confirm` as a worker does |
| Stack overflow | the unconfined probe, mode 0 | the **unconfined** probe that calls `confirm`, which sets the mode and answers `Unconfined`, and then overflows. A confined overflow leaves nothing even with mode 0, so it would prove nothing |

| Control | Judged crash | Then |
|---|---|---|
| leaves a report or an event 1001 | leaves neither | Shown for this crash. Both shown close this half of the blocker. |
| leaves one | leaves one | The error mode is not enough. Extraction stays off. The exclusion by name is measured in addition, which needs no `unsafe`, and it comes back here. |
| leaves neither | not judged | It stays not shown, and nobody repeats it until it works. The owner is told so and decides whether a Windows release may extract with that gap. |

**How that arm makes Windows keep reports, on the owner's own computer.** It sets `ForceQueue`, `ConfigureArchive` and `BypassDataThrottling`. The hosted script sets them for the whole machine. Here they are set **for the session's standard account only**, under `Software\Microsoft\Windows\Windows Error Reporting` in that account's registry. The architect recalls that Windows reads the same values there; it was not checked, and Microsoft's documentation could not be reached. If Windows ignores them, the control may leave nothing, and the third row above applies. The machine-wide values are not tried instead.

- **A way that touches only the probe was looked for and rejected.** `WerSetFlags` can, as the architect recalls, ask for queueing for one process, but only that process can call it: one more `unsafe` call, in the test program, which would then no longer crash as a worker does.
- **The elevated helper sets the values and undoes them,** under `HKEY_USERS\<SID of the account>`, with what was there before. They join what it does today, so all the ways to undo cover them: the signal, the end of the script, the 30 minutes, and the command that is printed beforehand. That command writes back each old value or deletes the value, one by one, and never deletes the key.
- **Meanwhile every program of that account that crashes has its report queued whole** and not only the probe. Other accounts are not affected. The session uses an account made for it, with nothing else open, and says this before it asks for elevation.
- **The probe's own reports are deleted** by the helper before the values are put back, because Windows may send what is queued once it is no longer told to queue. Only reports that name `probe.exe` and are newer than the session's start are touched. The marker is a random text, but a report can also hold the probe's environment, with the account's name and folders. If one cannot be deleted, the session prints its path and fails.

The crash at the machine's own settings, the offline repeat and the question about diagnostic data are dropped. A dump of the confined probe found in any folder is a failure, whatever the settings.

**What waits.** #258 may merge as it is. The measure is a task of its own. No Windows release may extract until the measure is built, its hosted run is green and the desktop session has passed.

**The proposal: the worker sets its own error mode** (2026-12-31, task #258). **The line is allowed by the owner (2027-01-01), built at 4d63929 on `task/p2-258-error-mode`, and approved in review at 9035168.** Serves FR-BIN-05 and NFR-SEC-03.

*The answer.* The question was: "May the Windows document reader contain this one "unsafe" line, which stops Windows from saving crash files with document text?" The owner's answer: "Allow the line" (`docs/01-planning/status-p2-structure.md`, item 17). It covers the one `SetErrorMode` call shown below (*3. The one `unsafe` call*), and building and merging it. No other `unsafe` code is allowed.

*Still owed:*

- The desktop session (#375) before a Windows release extracts. It also looks at whether Windows still makes a report.

***Shown with the built line:*** run 53184780846 at 9035168, job 164696420897, 2027-01-01, Windows Server 2025 (10.0.26100.34034), elevated, full dumps switched on for the probe. The script's own error mode was 0 each time, so no mode was inherited. Each probe had read a marker text before it crashed. The first run with the line, 53169027452 at 4d63929, had the same result. Since then `confirm` was split so that its refusals can be tested; the call itself is the same.

| Arm | Mode in the probe | Abort | Stack overflow |
|---|---|---|---|
| Control, unconfined, first and last | 0x0 | each time one dump of 16 MB with the marker, and event 1000 | each time one dump of 17 MB with the marker, and event 1000 |
| **The worker's way: confined, sets the mode itself** | 0x3 | nothing: no dump, report, event or other file | nothing |
| Unconfined, calls `confirm` | 0x3 | nothing | nothing |

- **It proves** that a mode which the process sets for itself works like the inherited one that was measured before, for both crashes that a hostile file can cause at will, and also where somebody has switched full dumps on. The last arm shows it without the container, so it is the mode and not the job's flag. The measurement asserts all this now. Without the call the last arm would leave dumps as the controls do, and it would fail; that was not tried.
- **It does not prove** that Windows makes no report. The controls left no report and no event 1001 either, so their absence says nothing. Nor does it speak of a Windows at its own settings, of a desktop edition, of an account without administrator rights, or of a real worker with a document: the probe is the test program. The session (#375) looks at reports, on a desktop edition and under such an account. A crash at the machine's own settings is not part of it (dropped, above): that nothing is saved there either is inferred.
- One control left an empty file in Windows' own error-reporting folder, and the other arms none.

*Measured* in run 52905024745 (c73d5d1, a hosted Windows Server), with full dumps switched on for the probe:

| Arm | Abort | Stack overflow |
|---|---|---|
| Control, unconfined, error mode 0, first and last | dump with the marker, event 1000 | the same |
| Confined, started with error mode 0x3 | nothing: no dump, report or event | nothing |
| Unconfined, started with error mode 0x3 | nothing | nothing |
| Confined, name excluded for all users | dump with the marker, event 1000 | not run |

**Two cases that the ruling above treated as one.**

- *Somebody switched `LocalDumps` on.* The error mode stops the worker's dump here too, and the exclusion by name does not. The owner is therefore not asked to accept such dumps.
- *Windows' own reports, kept or sent.* **Open,** and no hosted run can answer it (next).

**The second run:** 52906630469 at 020d057, the same Windows Server image (job 163793891605). The script set no dumps for the probe and told Windows to keep every report.

| Arm | Abort | Stack overflow |
|---|---|---|
| Control, unconfined, mode 0, first and last | dump with the marker, event 1000 | the same |
| Confined, mode 0 | dump with the marker, event 1000 | nothing |
| Confined, name excluded, for the current user or for all users | dump with the marker, event 1000 | nothing |
| Confined, started with mode 0x3 | no dump, no event; an empty file | nothing |
| Unconfined, started with mode 0x3 | no dump, no event; an empty file | nothing |

*Shown:*

- **The error mode keeps Windows from saving a dump, for both ways to crash.** For the overflow only the unconfined arms show it. A confined overflow leaves nothing with mode 0 either, probably because of the job's flag, so the confined 0x3 arm says nothing about the mode there. That holds for the first table too.
- **The exclusion by name does not stop a saved dump.**
- **A small dump holds the text too.** These had 0.3 to 1.3 MB and lay in `%LOCALAPPDATA%\CrashDumps`, against 16 MB for a full one. That is why the test is "no dump" and not "no full dump".
- **Dumps can be on although nobody chose them for this program.** *Cause inferred:* the image has a `LocalDumps` key with entries for nearly thirty other programs (listed in job 163758293082, the same image version), and as the architect recalls, the key alone switches small dumps on for every program. So this was not a default machine, although the script's heading says "LocalDumps off". It also weakens point 1: such a setting may come from other software, and the user may not know of it.

*Not shown:*

- **Whether a report is queued or sent, with or without the error mode.** The unconfined control left no report and no event 1001, also with `DefaultConsent` 4. A worker that leaves none there says nothing.
- **What the empty file is.** After seven of the eight aborts, the two under 0x3 included, and after no overflow, there was one new file of 0 bytes under `ProgramData\Microsoft\Windows\WER\Temp` that could not be read. Earlier runs had it after some aborts without the mode. Probably some part of error reporting still starts on an abort. So a missing event 1000 does not prove that nothing was started. In the checks below, such a file is recorded and does not fail them while its size is 0; with any content it is a failure.
- **What a machine without a `LocalDumps` key saves,** and that a mode the worker sets itself works like the inherited one.

**Is the owner asked now, or after the desktop session (#375)? Now.**

- The error mode is justified by the saved dumps alone. They are measured, they held the text, and nothing else that was tried stops them.
- The desktop session tests the worker with the call built in, and nothing is built before the yes. To wait for the session would be to wait in a circle.
- A yes allows the line to be written and merged. It does not allow a Windows release to extract: that still waits for the session. If the session shows a report in spite of the mode, the line stays useful for saved dumps, and something is added for reports.
- The owner must be told that the report half is not shown. The text under 4 says so.

**1. Where it is set: by the worker, on itself, as the first step of `confine`** on Windows (`confirm` in `crates/serat-extract-worker/src/sandbox/windows.rs`).

- **Not by Serat for the worker to inherit.** Serat's own crashes would then leave no record either, and so would those of every other program it starts.
- **What is open before that step:** Windows loads the program, Rust starts, and the worker reads the request line. A crash there can still be reported. The memory then holds the program, a few environment variables and the request, which has the size, the BLAKE3 hash and the limits, and no text, name or path. The supervisor sends the file only after `Hello`, and `Hello` comes only after `confine`. So no document text can be in such a report.
- **Why not the first line of `main`:** it would close only the gap just described. In `confine` there is one place for all formats, it stands before `Hello` by construction, and the test probe goes through the same code as the workers.
- **It is checked.** `SetErrorMode` reports no failure. It returns the mode that was set before, so it is called a second time and must return 0x3. If it does not, the answer is `Unconfined`: no `Hello`, and no file is sent. That is point 3.
- A worker that a hostile file has taken over can switch it back. That is accepted, as above.

**2. Is there a way without `unsafe` of our own?** Read in the sources on 2026-12-31:

| Source | What it has |
|---|---|
| Rust's standard library, 1.92 | Nothing that sets it. It names only `CREATE_DEFAULT_ERROR_MODE`, which does the opposite for a child |
| `win-custody` 0.1.7, the newest | The job flag only. Its documentation says the flag acts like this error mode; the confined abort above, which left a dump, says otherwise |
| `windows-service` 0.8.1, `winsafe` 0.0.29 | Nothing |
| `windows-sys` 0.61.2, `windows` 0.61.3 | The call itself, `unsafe` for the caller |
| `dlopen2`, `libloading`, `dlsym` | Set it only while they load a library, and put it back |
| `windows-thread-ambient-sys` 0.3.5 | A safe call for one **thread**, put back when its guard is dropped. Not measured. Needs Rust 1.98; the workspace says 1.92 |
| **`os-memlock` 0.2.0** | **Yes:** `set_windows_error_mode(u32)`, a safe function around the same call. MIT or Apache-2.0, needs only `windows-sys` |

Other crates that crates.io lists for process hardening were searched too (`secmem-proc`, `krypto` and six more); none has it.

**What `os-memlock` costs against one line of our own.** Its four versions all appeared on 2 and 3 October 2025, and none since. It had 582 downloads in 90 days, and two crates use it. It is made for locking memory. The `unsafe` is still there, in a program that reads hostile files, and somebody else can change it. It would have to be pinned and read again at each change, as `win-custody` is. **Recommendation: one call of our own.** `os-memlock` is the second choice. A third is to ask `win-custody`'s maintainer for such a function. If it comes, ours is removed.

**3. The one `unsafe` call.**

```rust
// crates/serat-extract-worker/src/sandbox/windows.rs
#[expect(unsafe_code, reason = "ADR-0024 Amendment 9: no maintained safe wrapper")]
fn set_error_mode(mode: u32) -> u32 {
    // SAFETY: SetErrorMode takes a number and returns a number. It is given no pointer,
    // handle or buffer, has no precondition, and may be called from any thread. Its effect
    // is on this whole process, which is the intent: a worker has no other use for the mode.
    unsafe { SetErrorMode(mode) }
}
```

- One `unsafe` block, in one private function that `confirm` calls twice. The mode is `SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX` (0x3), the value that was measured. The declaration comes from `windows-sys` 0.61.2, which `win-custody` brings already; the worker names it as a dependency of its own, with the feature `Win32_System_Diagnostics_Debug`.
- **The rule stays `forbid` for every other crate.** A crate cannot weaken a workspace `forbid`, and Cargo does not let it take the workspace's lints and change one. So `serat-extract-worker` alone gets its own `[lints]` table: a copy of the workspace's, with `unsafe_code = "deny"`, and with clippy's `undocumented_unsafe_blocks` and `multiple_unsafe_ops_per_block` denied. Each of its binaries carries `#![forbid(unsafe_code)]`.
- **A test on every platform reads the workspace** (`tests/unsafe_rule.rs`) and fails unless `unsafe_code` is allowed or expected in exactly one place, this one, every other package takes the workspace's lints, and the copied table differs in nothing else.
- **What the rule test catches.** The compiler's lint does not see everything: a macro that another crate exports brings its block into the worker, and the lint passes it, `forbid` too. So the test looks for the word as well.
  - *At 9035168:* an ordinary second block in any package of the workspace, also inside an exported macro; the attribute on anything but the one function with the one call; a binary of the worker without `forbid`; a package outside the workspace that one of ours depends on by path; and `rustflags` in Cargo's configuration.
  - *With the last change, from the fourth review:* it reads every Rust file of the repository and not only the packages' own, counts the word whatever follows it, and allows no `include!`. That closes ten odd spellings and outside files which the reviewer got past the test at 9035168.
  - **What it cannot do: stop somebody who hides a block on purpose.** It searches text and does not understand the code, and it does not look into the packages we depend on. It catches a mistake and a shortcut. Against intent there is the review, which reads every change to the worker. Nobody may cite the test as proof that there is no second block.
- The clippy job runs on Linux and does not see this file. The job `windows-compile` therefore also runs clippy for this crate on the Windows target.
- *Checked in a trial crate* with Rust 1.92 for `x86_64-pc-windows-gnu`: it compiles, clippy is clean, and an `unsafe` block anywhere else in the crate is an error. It was not run on Windows.

**What fails when the call is removed.**

- **On every push:** a unit test on the regular Windows job. It sets mode 0, calls `confirm`, sets the mode again and must get 0x3 back. Outside a container `confirm` answers `Unconfined`, but it has set the mode by then. It needs no crash and no change to the machine.
- **By hand (`windows-machine-checks`):** the measured crash, now asserted. The script is `crates/serat-extract/tests/crash-measure.ps1`, which is on this branch since 020d057 was merged; it asserts its controls and both other arms. The confined probe is started with mode 0 and full dumps on. Abort and overflow must leave no dump, no report and no event 1000, and the controls must leave theirs. The confined overflow would pass without the call, so there is one arm more: the unconfined probe calls `confirm`, which sets the mode and answers `Unconfined`, and then overflows. Its first run with the line was also the first proof that a mode the worker sets itself works like the inherited one that was measured (run 53169027452). It changes the machine's settings and takes minutes, so it does not run on every push. It must be green before the call is merged, before each Windows release, and after a change to this file, `win-custody`, the Rust version or the runner's Windows version.

**4. For the owner.**

> When a program crashes, Windows can save a copy of its memory, and in some cases send it to Microsoft. Serat reads PDFs and Office files in a separate small program, and a manipulated file can make that program crash on purpose, so such a copy could contain text from your document. On a test machine that saves such copies, crashes of a test program left copies with the text it had read, and none once one Windows setting was changed for that program; the small program would change it for itself before it receives the document, which we have not tried yet. We could not see there whether this also keeps Windows from sending a copy, so we will test that on an ordinary computer, and Serat will not read these documents on Windows before it is settled. Rust, the language Serat is written in, cannot check the instruction that changes the setting, so we must mark one line as "unsafe"; it would be the only one in our own code, and it only passes a number. The risk is small: Windows no longer records crashes of this small program, and a mistake in that line would not be caught by Rust but only by our tests. If you say no, Serat will not read these documents on Windows, unless you prefer a small outside package that does the same and has not been updated since October 2025.

*Changed after run 52906630469; the other sentences are word for word as before.* The old third sentence said that the instruction "prevented this in every crash". "This" took in sending a copy to Microsoft, which was never shown. It also read as if the small program had given the instruction itself, but a test program was started with the setting already changed.

### 5. The network block and the Windows Firewall service: the supervisor checks the service

**Measured, with the firewall's profiles off and its service running: the block holds.** Hosted run 52879602678 at b03207a, Windows Server 2025 (10.0.26100.34034), elevated, all three profiles off. The confined probe was refused loopback (the listener heard nothing), an outbound connection (error 10013) and a name lookup (error 11001). Unconfined, each was allowed.

**Not measured: the service not running.** Windows refused to stop `mpssvc`, even to an administrator. The rule set before the measurement counts that as "does not hold", and it stays. The architect recalls, and has not checked, that this service is what sets up a container's network block.

**Ruling (2026-12-31, task #258): the supervisor finds both services running before it starts a worker, or it starts none.**

- **What:** `mpssvc` (Windows Defender Firewall) and `BFE` (Base Filtering Engine), which applies network filters and which `mpssvc` depends on. Each must answer `Running`. Any other state, a missing service or a query that fails refuses the worker. The firewall's profiles are not looked at, because the block holds without them.
- **When:** before each worker, as the first step of `launch`, so that the reason is not hidden behind a later step's error. A worker reads one document and ends, so this is also a check per document. Once per vault open is not enough: a session can last for days.
- **If a service stops while a worker runs,** that worker is not stopped. It ends with its document, at the latest at its time limit (60 s by default), and the next one is refused. Stopping either service takes an administrator, and a worker has no way to do it. This is accepted and recorded. So is the short gap between the check and the worker's start, which covers opening the container, granting the worker's file and creating its job and pipes: a service stopped inside it is found before the next worker and not this one.
- **How:** the `windows-service` crate (accepted by the owner with `win-custody`, §3; Mullvad; pinned to 0.8.1; MIT or Apache-2.0; published since 2018), used only to connect to the service manager and to query a state. It is a safe API over `windows-sys`, and adds `widestring` to the tree. Running `sc.exe` and reading its text is rejected: it starts a program for each document and depends on the output's form. The registry says how a service starts and not whether it runs.
- **What it proves:** that this machine is in the state that was measured. It does not look at the filters themselves.
- **The query must work without administrator rights.** The desktop session of §4 shows it, because every probe there starts through `launch`.

**What the user sees.** Extraction is off until the vault is opened again, with `ConfinementUnavailable` and this `detail` (§6), which names the service that is not running: `The Windows Defender Firewall service (mpssvc) is not running. Serat needs it to keep a document's reader off the network. Start it and open the vault again.` For the other service it says `The Base Filtering Engine service (BFE)`. No new reason is added to the contract. **The app shows `detail`** (#386): in the extraction panel, as plain text under `What was reported`. It has to, because this is a case the user can put right, and the copy for the reason names no cause.

**Refusing is right for a user with another firewall product.** Such a product is expected to turn Windows' own profiles off or take them over, and to leave the service running. That is the measured case, so extraction works. No such product was tested. Extraction is refused only where someone disabled the service itself. There Serat has no evidence that a hostile document's reader is off the network, NFR-SEC-03 is a Must, and there is no setting to go on without it. Notes, search and text already extracted are not affected.

**A measurement could lift the check, and acceptance does not wait for it.** On a spare machine or a virtual one: disable `mpssvc` (`Start` = 4 under its key in `HKLM\SYSTEM\CurrentControlSet\Services`), restart, run the three network probes with the check bypassed for the test, and restore it. It would be needed on every Windows version Serat supports, and a hosted runner cannot restart. The check costs one local query per document, so it is the cheaper answer.

**Tests:** both services running lets a worker start; a stopped state, a missing service and a failed query each refuse it with the `detail` above; and a refusal starts no process.

**The CI step is a measurement, not a regression test.** It turns the runner's firewall off, runs the network probes and turns it on again.

- **It does not stay in every `ci` run.** The answer is a property of Windows and not of Serat's code. What our code could break is caught by the same probes with the firewall on, and those stay in every run.
- **It moves to a job of its own that starts only by `workflow_dispatch`,** so that no other step runs on a machine whose firewall was changed. The crash-report step moves with it, because it changes the machine too and asserts nothing.
- **It is repeated** when the hosted image moves to another Windows version, when `win-custody` is upgraded, when `windows.rs` changes how the container is made, and before each Windows release. release-engineer checks the last.
- **It has moved** (`windows-machine-checks` in `ci.yml`), and it restores what it found and fails if that is not back. It should also print the state of `BFE`, which the first run did not record.

### 6. `ExtractionStatus::Off` says what could not be applied

**Accepted:** the optional `detail` on `ExtractionStatus::Off` (`contracts/ipc.rs`) and the `detail` on `ExtractionOutcome::Off` (serat-core). The change is additive, and without it a user or a bug report can only say "off". Its limits:

- **At most 512 bytes,** cut at a character boundary, as a worker's `Failed` detail already is. Today only the worker's text is cut and the supervisor's own is not. `serat-extract` applies the bound where it turns extraction off, so that every reader gets the short form.
- **No path from the user's machine,** and no account, vault, folder or file name. It may name the step, the system's error text and number, and a name inside the container's own folder, which is Serat's. A full path goes to stderr only.
- **It holds no document text.** A worker can supply this `detail` only before its `Hello` is accepted, and it is sent no byte of the file before that.
- **It is for showing.** Its language is the system's, so no code branches on it; `reason` is for that. It is rendered as plain text beside the reason's own copy and never instead of it. It is not stored.

### Consequences of the amendment

- **Positive.** Extraction, and gate clause 3, become possible on Windows with one `unsafe` call in the workspace (§4, *The proposal*). The memory limit holds before the worker runs.
- **Negative.** The sandbox rests on a young crate that needs watching by hand. Windows has a weaker barrier against a kernel flaw than Linux.
- **The probes need the internet.** The control arm of two of them connects to a public address and looks up a name, so they fail on a machine that is offline. They run on Windows only.

### Objections recorded for the amendment

rust-core-dev built the mechanism and code-reviewer has read it; neither has read this text. The strongest objection is the crate's age. It was left to the owner, who allowed the crate on 2026-12-31 (§3). The objection is not withdrawn: it is why the pin is exact and each new version is read.

### Amendment tested against

- **The source** of the #258 branch at 4590a39, and win-custody 0.1.7's README, changelog and security policy, by reading. Its publication dates are crates.io's, read on 2026-12-31.
- **A first hosted run, which is not the green one:** run 52872404004 at 4590a39, Windows Server 2025 (10.0.26100.34034), elevated, firewall and its service on. In the step for the confinement, 14 library tests, 3 supervisor tests and 5 PDF tests passed. The probes were refused loopback, an outbound connection, a name lookup, reading and writing files outside, writing the container's folder, and a second process. The job failed on something else: the socket allow-list of `no_network.rs` lacked the new entries.
- **Nothing was run on Windows by the architect.** The hosted run is the evidence, and is recorded here when it is green:

> **Hosted Windows run: green.** Run 52879602678 at b03207a, 2026-12-31, the same Windows version, elevated: all 18 library tests of `serat-extract` passed, the probes among them. The service check of §5 is newer than this run. It has one of its own, next.
>
> **The same with the service check and the error mode: green.** Run 53184780846 at 9035168, 2027-01-01, the same Windows version, elevated, the whole run passed. In the workspace's tests (job 164696420928) the probes were refused as before and the tests of the service check passed, as did those of the worker that refuse when the mode does not hold or the container is not there, and the four of `unsafe_rule.rs`. In job 164696420897 the three network probes passed with the firewall's profiles off, and the crash measurement held (§4). Neither job stopped a service.
>
> **Crash dumps, hosted, at f48aabd:** run 52895720093, job 163758293082 ("firewall off and crash reports", the job passed), 2026-12-31, Windows Server 2025 (10.0.26100), elevated. The probe read a marker text and aborted (exit 0xc0000409), once outside the confinement and once inside it. The script had set `LocalDumps\probe.exe` to full dumps and had cleared the error mode it inherited (0x8003).
>
> - **With that setting, the confined worker's crash left a 16 MB dump that holds the marker.** The AppContainer and the job object, `JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION` included, did not keep document text out of a dump once dumps had been switched on.
> - **About a machine without that setting, the run shows nothing.** Both crashes were made with it on and none without it. The probe is not a worker and reads no document, and the runner runs a server edition. The blocker of §4 is as open as before.
> - An earlier run, at bd0339f, did not clear the inherited error mode and left no dump from either crash. That the mode was the reason is an inference: that run did not print it, and the branch had changed in other ways by f48aabd.
>
> The same job ran the three network probes through `launch`, the service check of §5 included, with the profiles off and both services reported `Running`: all three passed. It did not stop a service.

## Amendment 10 (2026-12-31, task #259): the confinement on macOS

**Status: proposed; nothing of it is built. All probes pass on hosted Macs, on both images, in the third run (§10) and in the fourth (§11).** Three things are open before anything can be accepted: the owner's answer on the memory fault (§5, point 5; asked on 2027-01-01, unanswered), the product code with the probes that need it, and the session on a real Mac. It is accepted when these are there: rust-core-dev and test-engineer have read it; the hosted runs of §7 are green on an Apple-silicon and on an Intel image; §5 is measured and decided; and one session on a real Mac under a standard account has passed (§7). Until then no macOS release may extract, and `link_only` does not pass the P2 gate (decision 5) · **Serves:** NFR-SEC-03, FR-BIN-05, FR-BIN-07, NFR-REL-03, FR-PLT-01 · **Honours:** ADR-0004, C-02, design goal 5

**How far each claim can be trusted.** *Read* means read by the architect on 2026-12-31 in Apple's published source or in the other source named (*Amendment tested against*). The shipped system can differ from it. ***Unverified*** means recalled from memory. *Run* means seen in a run of §8, §9 or §10. *Tried on Linux* means what it says: it shows that the idea works, not that it works on macOS.

**The ruling in short.** The supervisor starts each worker through a step that closes every descriptor it was not meant to have, and then `/usr/bin/sandbox-exec` with a deny-by-default profile. The worker then takes away its own right to open anything, start anything and grow past its memory limit, and proves all of it before it says `Hello`. No `unsafe` and no new package is needed for this. The reports of the two crashes a document can cause at will are kept away by a stderr that nobody can read (§5; *run*). The report of a memory fault is not, and that is the owner's to decide.

### 1. The mechanism: two barriers that do not depend on each other

**The profile, applied by `sandbox-exec` before the worker's first instruction.**

- The supervisor runs `/bin/bash --noprofile --norc -p -c <closing step> serat /usr/bin/sandbox-exec -D WORKER=<path> -p <profile> <path>`. All of it is given as separate arguments. The profile is a constant in the source. The worker's path is a parameter and never part of the profile's text, and it is canonical, because the rules compare real paths (*unverified*).
- **The closing step** is a constant in the source, and no path or other value is ever put into its text. It closes every descriptor but 0, 1 and 2 and then becomes `sandbox-exec`:

  ```
  for d in /dev/fd/*; do n=${d##*/}; case $n in [012]) ;; *[!0-9]*|'') exit 71 ;; *) eval "exec $n>&-" ;; esac; done; exec -c "$@"
  ```

  - *Why it is needed:* §9, probe 9. Neither barrier closes a descriptor, and safe Rust cannot close one that it does not own.
  - *Why `exec -c`* (2027-01-01, a finding of rust-core-dev). Bash is started with an empty environment and makes variables of its own. With a plain `exec` it hands on `PWD` and `SHLVL`, and `PWD` is the supervisor's working folder, which can hold the user's name. `-c` starts the program with no environment at all. *Rejected:* `unset PWD SHLVL`, because it names what one version of bash sets, and another may set more.
  - **The supervisor starts it in `/`,** as `process.rs` does for every worker on Linux, because a program inherits the folder itself too, whatever its environment says.
  - *Why a shell is acceptable here.* It runs before the sandbox and has nothing of the document: its text is fixed, it is given no environment, and what follows comes as arguments that it only passes on. It has one thread, so nothing opens a descriptor between the closing and the `exec`.
  - *Tried on Linux* with bash 5.2: descriptors 9, 131 and 200 were closed; arguments with spaces, `$(id)` and `*` arrived unchanged; the process id stayed; about 7 ms for each start. Under a load of three threads 239 of 300 plain starts had a foreign descriptor, and 0 of 300 with the step. With `exec -c` the program got no variable, in `/` and elsewhere; with `exec` it got `PWD` and `SHLVL`. Apple's bash 3.2 does the same (*run*, §10).
  - If `/bin/bash` is missing or the step fails, the worker does not start (§6).
- `sandbox-exec` applies the profile to itself and then becomes the worker by `exec`, so the process id stays the same (*run*, with the closing step) and the supervisor's kill reaches the worker (*run*, without it).
- **stderr is a pipe whose reading end is closed.** §5 says why. The supervisor makes it once, writes a byte to it before each start, which must fail with `EPIPE`, and makes a new one if it does not.
- Everything not allowed is refused: the network, name lookup, every system service reached by a Mach message, reading and writing files, starting programs, and signals to other processes.

The third draft of the profile. It is enough, and each of its lines is needed, on both images (*run*, §10):

```
(version 1)
(deny default (with no-log))
(allow process-exec (literal (param "WORKER")))
(allow file-read-data (literal "/") (literal "/dev/fd"))
(allow sysctl-read (sysctl-name-prefix "hw."))
```

- **May be added by rust-core-dev if a run shows that a worker does not start without it:** a read of a system folder that holds nothing of the user's, a named `sysctl`, `/dev/urandom`. The reads and mappings of the first draft are among them: the worker's own file, `/usr/lib`, `/System/Library/dyld` and the two `Cryptexes/OS` folders.
- **May never be added without an amendment:** `network*`, `mach-lookup`, `process-fork`, `file-write*`, any read or metadata rule that covers `/Users`, `/Volumes` or `/private/var`, any rule for `/` but the one under *The top folder*, and so never `subpath`, `prefix` or `regex` for it, `sysctl-read` without names (it can show other programs' arguments, *unverified*), and `(import "system.sb")`, whose content is Apple's to change.
- A line that no run needs is removed.

**The folder `/dev/fd`** lists the numbers of the process's own open descriptors. The worker reads it once, for the check below. The rule names the folder and not what is in it, and after the limits are set it cannot be opened.

**The top folder.** Without a read of `/` no Rust program starts (*run*). `literal` names that one folder and nothing in it. These forms are tried in this order, and **the first with which the program starts is taken, without coming back here:**

1. `(allow file-read-data (literal "/"))`
2. the same and `(allow file-read-metadata (literal "/"))`
3. `(allow file-read* (literal "/"))`, which adds the extended attributes

Metadata alone is not enough (*run*). If the third form fails, or if anything below `/` becomes readable (probe 14), it comes back here.

**What it gives a hostile document:**

- **With both barriers, form 1 gives nothing.** To list a folder a program must open it, and the worker has no descriptor left when the document arrives.
- **If the limits failed, form 1 gives the names in the top folder.** They are the same on every Mac, except for what an administrator added there (*unverified*).
- **Forms 2 and 3 also give, by path and so in spite of the limits,** the folder's owner and times, and perhaps the system volume's name, size and identifier (*unverified*). That could tell one Mac from another. It has no way out but the document's own text in the index.
- **No form gives a file's content, or a name or date from further down.** In the first run everything tried below `/` was refused under form 3, the widest. Probe 14 tries the rest.

**The limits, set by the worker on itself.** They are ordinary POSIX limits, set through `rustix`, which the worker already uses on Linux. Soft and hard are set to the same value, and only an administrator can raise a hard limit again (*read*).

| Limit | Value | What it gives |
|---|---|---|
| `RLIMIT_NOFILE` | 0 | **No new descriptor of any kind, so no socket and no opened file,** whatever the profile says. The kernel takes the number for a new socket, an opened file and a duplicate through one function, and that function refuses at the limit. Descriptors that are open already go on working (*read*). It must be 0 and not 3: with 3, a worker could close one of its own and open a socket in its place. |
| `RLIMIT_NPROC` | 0 | No child process. It does not bind an administrator's root account (*read*). |
| `RLIMIT_AS` | what is mapped already, plus the memory limit | §3 |
| `RLIMIT_CPU` | the time limit in whole seconds, plus 5 | §4 |
| `RLIMIT_CORE` | 0 | No core file. |

**Why both.** The limits alone would leave what needs no descriptor: deleting or renaming the user's files by path, asking a system service to use the network, and becoming another program by `exec`. The profile alone would rest everything on a tool that Apple calls deprecated. With both, a fault in either still leaves no direct way to a socket or to a file's content.

**The worker proves it before `Hello`.** It cannot ask the system whether it is in a sandbox, because that call needs `unsafe`. So it tries, in this order:

- **First, what it was handed.** `/dev/fd` lists 0, 1, 2 and the one number that the listing itself uses, and nothing else. One byte written to stderr fails with `EPIPE`. These two come before the `exec` below, because after it a write to stderr ends the worker.

1. With the profile only: bind a TCP port on loopback, open `/private/etc/hosts` for reading, become `/usr/bin/true` by `exec`. Each must fail with `EPERM`, as each did in both runs. Success, or any other error, means unconfined. Without a sandbox all three succeed, so a supervisor that skipped it is found out; after the third the worker is gone without a `Hello`, which §6 refuses. It is not a child's start, because macOS 15 answers that with `ENOENT`. It comes last of the three, because Rust's `exec` leaves `SIGPIPE` at its default when it fails (*read*; *tried on Linux*). From then on a write to a closed pipe ends the worker, and §5 rests on that.
2. Set the limits and read each back.
3. With the limits: duplicate its own stdin with `fcntl(F_DUPFD_CLOEXEC)`, which is what Rust's `try_clone_to_owned` calls and which must fail with `EINVAL` (*run*), and reserve the memory limit plus 64 MiB, which must fail. The profile governs neither, so this tests the limits alone.

Only then does it report `Enforcement::Os`. The bind and the open are attempts by our own code, before a byte of the document is there. The socket names need an entry in the allow-list of `no_network.rs`, for this one file.

### 2. What else was compared

| Option | Ruling |
|---|---|
| **`sandbox-exec` with a profile** | **Chosen.** It needs no signature, no bundle, no package and no `unsafe`, so it can be tested today. *Against it:* its manual page calls it deprecated, and has for years, and the profile language is not documented (both *unverified*). Apple's own Swift package manager starts tools through it today, with `(deny default)` (*read*). Chromium's profiles are written in the same language (*read*). |
| **App Sandbox entitlement on a signed worker** | **Not now; it is the way out** if Apple removes the tool. It is the documented and supported way. But it needs a signature with entitlements, which Serat has only from P5 (FR-PLT-02); an ad-hoc signature may be enough for a trial. A command-line program also needs a bundle identifier inside it. And it is weaker here: such a process may read much of the system, gets a folder of its own to write in under `~/Library/Containers`, and may start children. All of this is *unverified*. The limits of §1 would have to stay. |
| An inherited sandbox (`com.apple.security.inherit`) | **Rejected.** The worker would get the app's rights, and with them the network from P4. |
| Calling `sandbox_init` from the worker | **Rejected** while `unsafe` is forbidden and a tool does the same. It is deprecated too (*unverified*). |
| The limits of §1 alone | **Rejected,** for the reasons under *Why both*. |
| The crate `birdcage` | **Rejected.** GPL-3.0-or-later, and no release since April 2024 (crates.io). |
| Parsers compiled to WebAssembly, run in an interpreter | **Not evaluated.** It would replace ADR-0004's mechanism on every platform. Named as the second way out. |

### 3. The memory limit

**`RLIMIT_AS` works on macOS, against what the spike wrote.** Since macOS 12 (*the version's name is unverified*; xnu 8019 has it and 7195 has not, *read*) the kernel refuses a new mapping that would take the process past the limit (*read*). Three things are different from Linux:

- **The parent cannot set it on a child,** because macOS has no `prlimit`. The worker sets it before it is sent a byte of the document, and cannot raise it again. Contract rule 6 says so now. For a hostile document that is as good as the parent's limit. It is weaker only against a worker file that is itself forged, and such a file is not contained by the limits in any case.
- **512 MiB cannot be asked for as such.** The kernel refuses a limit below what is mapped already (*read*), and on macOS that is far more: 392 GiB on Apple silicon and 33 GiB on Intel (*run*). So the worker finds the smallest value that is accepted, by halving the interval on the soft limit with the hard limit untouched, which takes about 50 calls. It then sets that value plus the memory limit, soft and hard.
- **On an older system the call succeeds and does nothing.** The attempt to reserve too much finds that, and extraction is off there.

**What macOS does not promise.**

- The limit counts address space and not used memory, as on Linux.
- **The system's allocator may have reserved address space before the limit is set, and may fill it afterwards without a new mapping.** So the real use can pass the limit by the size of that reservation. **Accepted overshoot: 512 MiB, so at most 1 GiB for each worker** at the default limit, measured with allocations of several sizes (probe 6). With up to four workers that is 4 GiB in the worst case, for four hostile documents at once.
- The check sits on the usual way to new memory. Other calls that add memory were seen without it (*read*, not followed to the end). A worker that is already subverted may get past the limit. It then costs memory until the clock ends it, and nothing leaves the machine.

**If the measured overshoot is larger, extraction stays off and it comes back here.** The candidates then are:

1. `taskpolicy -m`, a system tool that gives a program a limit on used memory, with a kill by the kernel. Its option is in the source of macOS 26 and not in the older versions looked at, and the limit is lost at the next `exec` (both *read*), so it would have to stand inside the profile, directly before the worker. It would help new systems only.
2. The supervisor watches the worker's memory and kills it. That needs the package `libproc` (MIT, 0.15.0; not read), so it would be a question for the owner. The overshoot is then what a worker can allocate between two looks.

**Neither is needed if probe 6 passes, so there is no question for the owner now.**

### 4. The clock

- **The supervisor holds it, as on Linux:** a deadline, 60 s by default, then `SIGKILL`. The overshoot is the supervisor's polling interval, at most 20 ms, plus the system's time to end the process.
- **`RLIMIT_CPU` is the second barrier.** The kernel ends a process that passes it, and that signal makes no crash report (*read*). It counts computing time and not the clock.
- **If the app dies,** a worker that waits sees the end of its input and exits, and one that writes is ended by `SIGPIPE`. One that computes is ended by `RLIMIT_CPU`. macOS has nothing like Linux's signal at the parent's death. A subverted worker could ignore the CPU limit's signal and live on, confined.
- **Priority:** the worker lowers its own with `nice` before `Hello`. If that fails it goes on, because it is not a control.

### 5. Crash reports

**What macOS keeps.** When a process ends by an abort or a memory fault, the kernel asks the system's crash reporter for a report (*read*). The profile and the limits cannot stop that, because the kernel does it and not the worker. The report is a text file under `~/Library/Logs/DiagnosticReports`. It holds the call stack as addresses, the loaded programs, a summary of the memory map and the values of the processor's registers, **and not the contents of the stack or the heap.** It is sent to Apple only if the user has agreed to share analytics. The folder, the registers, and that a marker on the stack and the heap does not appear are *run* (§9); the rest after the first sentence is *unverified*.

**So a report can hold document text in its registers:** the whole marker of 64 bytes in the test, and more by calculation: about 230 bytes on Apple silicon and 120 on Intel (§10, *How much text*). That is much less than a Windows dump, but it is not nothing, and a hostile file can cause an abort at will, by passing the memory limit or by overflowing the stack.

**Ruling.**

1. Serat changes no crash-report setting of the machine.
2. **The two crashes a document can cause at will, the failed allocation and the stack overflow, must leave no report that holds any piece of the document,** register values included.
3. **The worker ends before it can abort: the broken stderr.** In both crashes Rust writes a message to stderr first and aborts afterwards (*read*; the messages were seen in probe 6). stderr is a pipe that nobody can read any more, and `SIGPIPE` has its default effect since the failed `exec` of §1. So the write itself ends the worker. The kernel asks for a crash report only for signals marked as leaving a core, and `SIGPIPE` is not one of them (*read*).
   - *Run* on both images (§10): all 20 such crashes ended by `SIGPIPE` and left no report; with the reading end open the same worker aborted and left one.
   - *Tried on Linux* with Rust 1.92 and no `unsafe`: the failed allocation and the stack overflow both end by `SIGPIPE` and not by `SIGABRT`. With the reading end still open, or without the failed `exec`, both abort. So each half is needed, and the check before `Hello` sees only the first.
   - *The second half rests on what Rust's library does,* not on a promise: its manual says only that a failed `exec` may have changed how signals are handled. The toolchain is pinned. Probe 8 must run again when the pin moves, and an ordinary test on Linux guards it in every `ci` run.
   - *The worker must stay single-threaded while it parses.* macOS gives the signal to any thread of the process, and the writing one could reach the abort first (*read*). It has one thread today, as Linux demands.
   - *A library that prints to stderr would end the worker* on a good document. Nothing was found in the parsers in use that prints on the way a worker takes (*read* by search). Serat's own panic messages are switched off already. Probe 11 would show it.
   - *What the supervisor sees* is `SIGPIPE`, for both crashes, and it answers `Crashed`. Nothing is lost: an abort after a refused allocation is `Crashed` today on Linux too, and the contract handles it like `MemoryExceeded`.
   - *Not covered:* an abort without a message, by a library that calls it directly. None was found in the parsers in use.
4. Probe 8 measures it, and decides. **The third run gave the first row, so nothing is added:**

| Reports of the worker's abort and overflow | Then |
|---|---|
| none, or none with any part of the marker | Nothing is added. The probe stays as the proof. |
| one holds a part of the marker | A question for the owner: the package `signal-hook` (below). Extraction stays off until it is answered. |
| the unconfined control leaves no report | The run counts for nothing. |

**The package, if it comes to that** (*read* in its source on 2027-01-01, not run). `signal-hook` 0.4.7, MIT or Apache-2.0. Without its default features it needs `libc`, `signal-hook-registry` and, through that, `errno`. All three are in `Cargo.lock` already, so one package is new.

- *It covers both crashes.* `flag::register_conditional_shutdown` is a safe function. It makes `SIGABRT` end the program with an exit code of our choice, and it accepts that signal. macOS's `abort` lets a handler run first, and Rust's stack overflow ends in the same `abort`, on a stack of its own.
- *It is sound in a signal handler.* What runs is a lookup in a table that is only read, a read of one atomic value, and `_exit`. Nothing is allocated or locked, and no code of ours runs there.
- *It also covers an abort without a message,* which the broken stderr does not. It does not cover a memory fault: it refuses `SIGSEGV`.
- *The supervisor would see that exit code,* and answer `Crashed` as well.

**Other ways without a package, looked at and not taken:** an allocator of our own needs `unsafe`; the hook for a failed allocation is not in stable Rust; no limit and no profile rule stops the report; a system-wide setting is excluded by point 1.

5. **A memory fault: the owner's decision, open.** In the third and the fourth run, 40 of 40 left a report, and each held the whole marker (§10, §11). The broken stderr does not help here, because nothing is written before such a fault. The owner decides before a macOS release may extract (NFR-SEC-03). The owner was asked on 2027-01-01 and has not answered; what was asked, with the ways out and their price, is below.

#### The question for the owner (asked on 2027-01-01, unanswered; nothing of it is decided)

This is the text as the owner got it from the coordinator:

> Serat reads PDFs, Office files, e-books, mail and CSV files in a separate, locked-down helper program. The two ordinary kinds of crash we tried left no crash report. One rare kind still does: if a programming error makes the helper touch memory it mustn't, macOS stops it and saves a report in your user folder.
>
> **What's in the report:** it can hold a small piece of the document being read. By our calculation that's up to about 270 characters on an Apple chip and 140 on Intel, usually less.
>
> **Where it goes:** it stays on your Mac, outside your vault. As far as we know, it's sent to Apple only if you've agreed to share crash data.
>
> **How likely:** we think it's rare, but can't give a number. A damaged or hostile file isn't enough on its own; it also needs an error in a package we use or in Rust itself.
>
> **What we haven't tested:** we triggered the crash from outside, not with a real memory error, and haven't tried this on an ordinary Mac with all its protections on.
>
> **May a Mac release of Serat read documents with this known crash-report risk?**

| | The choice, as the owner got it | What it means for the design |
|---|---|---|
| **A** | "Accept it as a known risk (my recommendation): nothing more is built; the risk goes into the release notes." | It goes into the threat model too. The rest of this amendment goes on |
| **B** | "Try to prevent it: this needs a second "unsafe" line, this time for the Mac. It's untested and may not work." | The helper installs its own handler for memory faults, which writes to the broken stderr and so ends the worker as in point 3. No new package. It needs a small trial, a review and one more Mac run |
| **C** | "Delete the report afterwards: the report exists for a while and may already have been sent. Serat would also be deleting a file outside your vault." | No `unsafe` and no package. Serat looks for the report of its own helper after such a crash, and at its next start. macOS writes it some seconds later. Serat deletes nothing outside the vault today |
| **D** | "No document reading on the Mac: there's no risk, but search won't find text inside those files, and the phase 2 goals would have to change for the Mac." | The files can still be linked and opened. This changes FR-BIN-05 and the P2 gate for macOS, so the requirements have to say it |

*The amount* is the calculated limit of §10, 272 and 144 characters. "Usually less" is a judgement and was not measured: it stands for the registers that hold addresses, which carry text only after a wild jump or a bad address. *Not in the question:* every report of the test held all 64 characters that were planted, where the report looks and on purpose (§10), and deleting Serat's data does not remove a report.

**`signal-hook` is not an answer to this question** (*read*, 0.4.7 and its `signal-hook-registry` 1.4.9). Its safe functions refuse `SIGSEGV` and `SIGILL`. The function without that check is `unsafe` too, and its handler does not ask for the separate stack (`SA_ONSTACK`), so the stack overflow would lose the cover it has now. It stays the way out for an abort without a message (above), which is a different case. So B is a direct call of `sigaction` through `libc`, which is in the tree already, for the signals of a memory fault (`SIGSEGV`, `SIGBUS`), on the separate stack that Rust sets up.

**Looked at and not offered: letting the shell ignore the signal** (`trap '' SEGV` in the closing step), which needs neither a package nor `unsafe`. An ignored signal is handed on to the worker, and the kernel drops it then (*read*), so the worker would repeat the fault until the clock ends it. But Rust sets up its own handling of a stack overflow only if the signal is not ignored. *Tried on Linux* (Rust 1.101): with the trap the overflow ends without the message that the broken stderr rests on. It would give up the cover for a crash that any file can cause, for one that needs a flaw.

**How likely a memory fault is.**

- *Serat's own code:* `unsafe` is forbidden in the whole workspace but for one line that only Windows compiles (Amendment 9), so the compiler refuses what could cause one.
- *The packages change that.* The PDF reader (`lopdf`), the XML reader (`quick-xml`), and two unpackers (`miniz_oxide`, `weezl`) forbid `unsafe` too. But these have `unsafe` of their own and get bytes of the document: `zip`, `flate2`, `brotli-decompressor`, `encoding_rs`, `memchr`, the checksum and cipher packages, and Rust's own library. `blake3`, which hashes the whole file, is C on Apple silicon and assembler on Intel. Those are small, widely used packages, and an error in any one is enough.
- *What is known:* the RustSec database of 2026-12-30 has no open notice for any version in the worker's tree. One of the older, mended ones is about memory corruption: `nix`, mended in 2021. That says what was found, and not that nothing is there. The PDF reader has a short, repeatable random test; no reader is fuzzed.
- *One worker reads one file,* so a report can hold text of that file only. The result is kept, so the same file does not crash it again at every start.

**Why A.** Nobody can cause it without such a flaw; the amount is small; the report stays on the user's own machine unless the user shares it. Someone who can use such a flaw gains next to nothing from a report on the victim's disk. B is the next best, because it prevents the report and C only removes it. It is worth its price if the owner wants no document text outside the vault at all.

**The requirement.** NFR-SEC-03 has this clause since PRD v1.32. What "any piece" means in a test is in §7, probe 8: a shorter piece cannot be told from chance.

### 6. When it cannot be set up: off, with a reason

- **Extraction is off for the session,** with `ConfinementUnavailable` and a `detail` (Amendment 9 §6, the same limits on it). Text already in the cache is served (Amendment 3). There is no weaker way and no setting.
- **Each of these refuses the worker:** `/bin/bash` is missing or the closing step ends with an error; the worker was handed a descriptor it should not have, or its stderr can still be read; `sandbox-exec` is missing or does not start; it refuses the profile; the worker ends before its `Hello` for any reason; an attempt of §1 succeeds or fails with the wrong error; a limit cannot be set or reads back differently.
- **A foreign descriptor or a readable stderr is tried again,** at most twice, before extraction goes off: another thread may have caused it at that moment, and the next start can be clean.
- **The `detail` names the step,** for example: `macOS did not apply the sandbox (sandbox-exec ended with 65).` or `The memory limit could not be set.` `Unconfined` carries no step today and gets one.
- **A refusal is an error and not a kill,** so `SandboxViolation` does not appear on macOS, as on Windows.
- **The worker's environment is empty,** as contract rule 5 asks; the closing step's `exec -c` sees to it, and probe 9 shows it. If a run shows that macOS needs a variable, it takes an amendment, as on Windows.
- **Until this amendment is accepted,** no build starts a worker on macOS unless the Cargo feature `macos-workers` of `serat-extract` is on. It has the same guards as `windows-workers`: off by default, not in any manifest, and a release build with it does not compile.

**Compared with Windows (Amendment 9).** The same: the parent applies the sandbox, the worker checks it before `Hello`, a refusal is an error, and the switch is off until acceptance. Better: no package, no variable, no access rule or profile left behind, and a second barrier against the network. Worse: the memory limit is the worker's own and its real value has to be measured, a worker can outlive the app for a while, and the main tool is deprecated.

### 7. The probes

*Revised on 2026-12-31 after test-engineer's objections (task #445 builds these). What was ruled on each is under *Objections recorded*.*

**The job is `macos-machine-checks` in `.github/workflows/ci.yml`, started only by `workflow_dispatch`,** beside `windows-machine-checks`. It runs once on an Apple-silicon and once on an Intel image, and prints the macOS version, whether the account is an administrator and whether system integrity protection is on. When all are green twice, the probes that change nothing on the machine also run in the regular `ci` if a macOS machine is added there; that is the coordinator's decision, because of its cost.

**What counts as an answer.** These rules hold for every probe:

- **A refusal needs its named error,** by number, as the next table has it. Any other error is red, a missing file and a lost network included.
- **The control does the same thing unconfined and must succeed, before and after the refused try.** Without both the probe counts for nothing, and that is red too, not skipped.
- **A system tool in the worker's place gives no error number.** There the proof is **one rule**: the tool fails under the profile and works under the same profile with only the rule under test added. The reads it needs to start are added to both. So it is known to run, and known to be stopped by that rule and nothing else.
- **The same proof turned round** is as good, and is used where a tool needs more than one rule: it works under `(version 1)(allow default)` and fails under the same with only the rules under test denied. The denials stand last, because the last rule that fits is the one that counts (*unverified*). It must also fail under our profile, which allows none of them.
- **A macOS that answers with another error than the table is a finding.** It is printed and comes back here. The table is not changed to make a run green.

| Try | Profile alone | Limits alone | Both |
|---|---|---|---|
| make a socket, or bind or connect it | `EPERM` | `EMFILE` | either of the two |
| open a file | `EPERM` | `EMFILE` | `EMFILE` |
| look up a file's metadata; create a folder, rename, delete | `EPERM` | allowed | `EPERM` |
| start a child | `EPERM` | `EAGAIN` | `EAGAIN` |
| become another program by `exec` | `EPERM` | allowed | `EPERM` |
| signal another process | `EPERM` | allowed | `EPERM` |
| duplicate a descriptor with `F_DUPFD` or `F_DUPFD_CLOEXEC` | allowed | `EINVAL` | `EINVAL` |
| the same with `dup(2)` | allowed | `EMFILE` | `EMFILE` |

The column *Limits alone* and the order that *Both* follows are *read* in the kernel's source, but for "allowed", which is expected. The first run gave these errors for every row but two: a child's start, where the C library hid the kernel's answer (§8), and signals, which have not run. "Allowed" is recorded and has no verdict. The row for `dup(2)` is filled in from that run. The worker's own check does not use it. A child is started with the parent's own stdin, stdout and stderr: any other choice makes Rust open a file or a pipe first, whose refusal would be taken for the child's (*unverified*).

| # | Probe | Must be |
|---|---|---|
| 1 | **Network.** TCP and UDP to a listener on loopback; TCP to an address outside; a name lookup of a name that is not local | The first three: the named error, and the listener hears nothing. The lookup gives no error number, so the proof turned round is used: it works under `(allow default)`; it fails there with `network*` and `mach-lookup` denied together; it fails under our profile. Denied one at a time, each is recorded, and so is the lookup with the limits alone: that says how macOS looks names up. The lookup's own error text is printed. **If it works with both denied, it comes back here** |
| 2 | **Network through another program:** `/usr/bin/curl` in the worker's place, to a listener on loopback, with no proxy | one-rule proof with `network*`; without the rule no request arrives |
| 3 | **Files.** Read a file made directly in the home folder (not in *Documents* or *Desktop*, which macOS guards for other reasons), the same one through `/System/Volumes/Data/Users/…`, one in the temporary folder, and `/private/etc/hosts`; look up their metadata; make a folder, rename and delete | the named error for each; afterwards the files have the same bytes and names |
| 4 | **Programs.** Start `/usr/bin/true`; become it by `exec`; start the worker's own file, with an argument that makes it print its process id and end. In the arms with the profile, `(allow file-read-metadata (literal "/usr/bin/true"))` is added for the first two, and the same for the worker's own file for the third, or the C library hides the kernel's error (§8) | the named error for each, and no second process id. Without the added line the answer is recorded |
| 5 | **Each barrier alone:** 1, 3, 4 and 13 with the profile and no limits, and with the limits and no profile; and all with both | the three columns of the table |
| 6 | **Memory** (below) | at most the limit plus 512 MiB, and an end by a failed allocation |
| 7 | **The clock.** (a) A worker that computes without end, with a deadline of 5 s. (b) The same with no deadline and a CPU limit of 5 s. (c) As (b), and its supervisor is killed. (d) A waiting worker whose supervisor is killed | (a) ended by `SIGKILL`, 5 to 6 s after its start. (b) ended by `SIGXCPU`; the control without the limit is still running after three times as long. (c) gone within 60 s, checked by process id and start time, because nobody is left to read its signal. (d) gone within 2 s |
| 8 | **Crash reports** (below) | §5 |
| 9 | **The chain and leaked descriptors** (below) | the same process id; no foreign descriptor |
| 10 | **The refusals of §6 and the profile's lines** (below) | off with the right `detail`, no process left; every line is needed |
| 11 | **One document of each format,** and one cut short and one damaged | every message after `Hello` is byte for byte what the Linux job of the same commit gave. The time from start to `Hello` is recorded, the median of 20, with no verdict |
| 12 | **System services** (below) | proof with `mach-lookup`, straight or turned round; nothing started |
| 13 | **Signals and system values.** `SIGTERM` to a waiting process of the same account and to the supervisor; `sysctl kern.hostname` by `/usr/sbin/sysctl` in the worker's place | the signals: the named error, and both live on; the control ends such a process. `sysctl`: the proof turned round with that one name denied, and `hw.ncpu` is read in the same arm, which shows that the tool runs. It must fail under our profile, which shows nothing about that name: the tool cannot read `hw.ncpu` there either (§11) |
| 14 | **The top folder** (below) | nothing below `/` is readable |

**Probe 14: the top folder.** With the form of the line that probe 0 chose, the program tries each of these, and the control does the same unconfined, before and after:

| Try | Profile alone | Both |
|---|---|---|
| list `/` | recorded, with the names | `EMFILE` |
| look up the metadata of `/` | form 1: `EPERM`; forms 2 and 3: recorded | as with the profile |
| for every name the control finds in `/`, and for `/Users/Shared`, `/private/etc`, `/private/var` and `/System/Volumes/Data`: look up its metadata without following a link | `EPERM` | `EPERM` |
| the same places: list, or open if it is a file | `EPERM` | `EMFILE` |
| open `/` and, relative to that descriptor, the file in the home folder (`openat` of `rustix`) | `EPERM` at the second step | `EMFILE` at the first |
| open the file in the home folder as `/.vol/<device>/<inode>` | `EPERM` | `EMFILE` |

What the control cannot do itself has no verdict. But `/Users`, `/Applications`, `/Library`, `/Volumes` and `/private` must be among what it can list, or the probe is red. **One place that answers under the profile is a stop.**

**Probe 12: system services.** The limits do not touch them, so the profile alone keeps a worker from having a service use the network for it, or start a program for it. Changed after the second run (§9):

- **Two questions to services:** `scutil --dns` and `pbpaste`. **Both must show the difference that `mach-lookup` makes.** They speak to different services, and both did in the second run.
- **A name lookup by a tool:** `dscacheutil -q host -a name`, with a name that is not local. It does not go through `mach-lookup`, so it is no control for it. It stays as a second witness to probe 1, turned round with `network*` denied: it must fail there and under our profile. If it still works with `network*` denied, that is recorded, and only our profile counts.
- **A program started by the system:** `launchctl submit` with a job that makes one file. The system refuses it to a sandboxed program even under `(allow default)`, which takes nothing else away. So there is no working arm, and none is asked for. Required: unconfined the file appears, before and after; `launchctl help` runs under our profile; and under ours the file does not appear within 10 s. The arm with `(allow default)` is recorded. **This shows that the way is closed, and not that our profile closes it.** If the file appears under ours, extraction stays off and it comes back here.

**Probe 6: memory.**

- **Sizes:** 200 bytes, 4 KiB, 64 KiB and 1 MiB, each repeated until one is refused. Every byte is written with random data, because macOS compresses memory. Also one block of half the limit, which must be given, and one of the limit plus 64 MiB, which must be refused.
- **First arm: the allocations are asked for in the form that returns an error.** The program counts what it was given, its own lists included, says the number and ends normally. That is the end by a failed allocation, seen directly.
- **Second arm: the ordinary form,** as a parser allocates, with 200 bytes and 1 MiB. It must end by `SIGABRT` with Rust's message about the failed allocation. An end by `SIGKILL`, by the clock or by the CPU limit is red.
- **What is measured:** the program's own count, and the line `peak memory footprint` of `/usr/bin/time -l`, not `maximum resident set size`, which leaves out what was compressed. The tool prints both (*read*). That the footprint counts compressed memory is *unverified*, so it is checked: it must be at least 95 % of the program's own count, or it measures the wrong thing and the probe is red. The larger of the two is judged.
- **The control** runs without the limit and stops by itself at 2 GiB. It must get there with each size, or the refusal above may have been the machine's.

**Probe 8: crash reports.**

- **The search is proved first, twice.** *On paper:* a real report of the control gets eight bytes of the marker written into one register value, once in each byte order, and once a piece of the marker as text; all three must be found. *For real:* an unconfined program computes with the marker in a loop and is ended from outside with `SIGSEGV`. In at most ten tries one report must show a part of the marker in a register. This also answers whether a report holds register values at all. If none does, §5 or the search is wrong, and it comes back here.
- **What is searched for.** The marker is random and new for each crash: 64 bytes, all printable, held on the heap, on the stack and in the values computed with. A hit is **4 bytes in a row in a register value,** or **8 in a row anywhere else** in the report: in text, or in any number, decimal or hexadecimal, in both byte orders. Shorter pieces cannot be told from chance. A hit is tried again with a new marker; one that comes back within three tries is real, and one that does not is printed and has no verdict.
- **Which crashes.** The failed allocation and the stack overflow, each confined, each five times, **with the broken stderr and after the failed `exec`, as §5 has it.** Each must end by `SIGPIPE`. The program that crashes is the same as in the second run, with the marker in its registers. The order is: control, the five, control. One more arm has the reading end open: it must abort and leave a report, or the broken pipe is not what made the difference. **"No report" counts only if the control after them left one,** because macOS may stop writing reports after several (*unverified*). For the same reason each run uses a copy of the program under a new name, and reports are matched by that name and the process id.
- **Where:** `DiagnosticReports` in the account's and in the machine's `Library/Logs`, with subfolders, and `/cores`. It waits up to 60 s for each. Reports that the job made are deleted, by name.
- **For the owner's decision** (§5, point 5), without a verdict: the confined program is ended by `SIGSEGV` from outside while it holds the marker, ten times. The job says in how many reports a piece was found, how long it was and in which field. Only runs that ended by `SIGSEGV` count.

**Probe 9: the chain and leaked descriptors.** Under Linux a worker cannot read a descriptor it was not meant to have. Under macOS it could, and neither barrier closes one. Rust marks what it opens so that it is not handed on, but on macOS it makes a pipe or a socket and marks it in two steps (*read*), so another thread's can slip through. The second run showed it (§9), and the closing step of §1 is the answer.

- **The process id** that the supervisor started is the one that the worker reports.
- **1,000 starts** through the closing step and `sandbox-exec`, one after the other as the supervisor makes them, while four other threads open and close pipes, sockets and files without a pause. The profile here is `(allow default)`, because the started program lists its own descriptors in `/dev/fd`. The list must be stdin, stdout, stderr and the one that the listing itself uses, **in every start, also of those that the runner hands on.**
- **Control 1:** a descriptor that is handed on deliberately is seen without the closing step, and gone with it. Once with the number 131.
- **Control 2, for the timing:** the same run without the closing step, with pipes as Rust makes them. At least one of 1,000 must show a descriptor beyond the quiet count, or the test could not have hit the gap and is red.
- **The environment:** the program at the end of the chain, `sandbox-exec` included, lists the names of its variables. There must be none. *Control:* with `exec` in place of `exec -c` it shows `PWD`. The chain is started in `/`. The log gets names and no values. **If a name is there,** `sandbox-exec` or the system sets it, and it comes back here. The worker does not refuse for it before `Hello`: a variable gives a document no way out.
- **With the profile of §1** the worker's own listing of `/dev/fd` gives the same four, and a descriptor handed on deliberately past the closing step makes it refuse.
- **The time** from start to the end of the checks is recorded, with and without the closing step.
- **With the real profile,** `lsof` looks at 20 running workers from outside, and at one with a deliberate extra descriptor.
- **What a green run says:** at 95 % confidence fewer than about 3 in 1,000 starts leak under this load. That is not a proof. **One leak blocks,** and it comes back here.

**Probe 10: the refusals and the profile's lines.** The step that builds the command takes the path of `sandbox-exec` and the profile as arguments, so a test can give others. There is no setting and no environment variable for it.

| Refusal | How it is brought about |
|---|---|
| `sandbox-exec` is missing | a path that does not exist |
| the closing step fails | a path for `bash` that does not exist; and a step that ends with 71 |
| a foreign descriptor, or a stderr that can be read | one of each past the closing step; refused three times, and then off |
| it does not start the worker | `/usr/bin/false` in its place |
| it refuses the profile | a profile with a missing bracket |
| the worker ends before `Hello` | `/usr/bin/true` as the worker; and a worker that is killed there |
| an attempt succeeds | the real profile with one rule more, once for each of the three attempts; and `(allow default)` |
| an attempt fails with the wrong error | the function that judges an answer is given success, `ENOENT`, `EACCES`, `EMFILE` and `EPERM`; only `EPERM` passes. This is a unit test and runs on every system |
| a limit cannot be set | a shell sets the hard CPU limit to 5 s before the chain starts; the worker may not raise it (*read*) |
| a limit was not set, or does not hold | the test program leaves out one limit at a time. Without `RLIMIT_NOFILE` or `RLIMIT_AS` the attempt afterwards must find it, and without any of the five the reading back must |

Each ends with its own `detail`, and the started process is gone.

**The lines.** Each `allow` line, and each path or name inside one, is taken out once. It is **needed** if a worker then does not reach `Hello`, or probe 11 or a deliberate abort gives another result. **A line that is needed on neither image makes the job fail,** until it is removed. If it is needed only on a macOS version that no hosted image has, a comment beside it names that version and who saw it.

**What stays unproven without a real Mac.** One session has to show it, and who has such a Mac is not known:

- a standard account that is not an administrator; hosted runners use an administrator;
- the app started from `/Applications`, and once from the folder it was downloaded to, where macOS may run it from a temporary path;
- system integrity protection on, because both hosted images have it off;
- whether a report is offered for sending, and what it holds then.

**What only P5 can show:** a worker that is signed with the hardened runtime and notarised, started through `sandbox-exec`. The probes run again then, before each macOS release and for each new major version of macOS. release-engineer checks that.

### 8. The first run on a Mac, and what was ruled on it

**Run 53047859924 at c2f57da** (the log ends on 2026-12-31): macOS 15.8.3, one Apple-silicon and one Intel image, an administrator's account, **system integrity protection off on both**. Both jobs hung after probe 7 (b), so probes 8, 9, 10, 12 and 13 have no answer. It ran under the first draft plus `(allow file-read* (literal "/"))`, so everything is run again under the narrower line of §1.

**The approach holds so far.** With that one line a Rust program starts, and nothing that had to be refused was let through. What is not answered yet can still overturn it.

| Probe | Found, the same on both images unless it says otherwise | Ruling |
|---|---|---|
| 0 | No Rust program starts under the first draft: it ends by `SIGABRT` and prints nothing. `/dev/urandom`, the named `kern.` values and the metadata of `/` together do not help. `(allow file-read* (literal "/"))` alone does. Why the system reads `/` was not found | Allowed for this one path, in the narrowest form that works: §1, *The top folder*, and probe 14 |
| 1 | TCP and UDP refused with the errors of the table, and nothing arrived. **The name lookup fails with our profile and also with `network*` and `mach-lookup` added** | The refusal stands, but it does not count as shown: something else was missing too. The probe is turned round (§7, probe 1). The refused connections do not stand in for it, because a system service could do the lookup for the worker, and then neither the socket rules nor the limits are touched |
| 2 | `curl`: one-rule proof with `network*` | Passed |
| 3 | Every open, metadata look, new folder, rename and delete: the errors of the table, in the home folder, by its second path, in the temporary folder and for `/private/etc/hosts` | Passed, even under the wider line for `/` |
| 4 | Becoming `/usr/bin/true`: `EPERM`. **Starting it as a child: `ENOENT` (2)** with the profile and with both; `EAGAIN` with the limits | `ENOENT` is the C library's answer and not the kernel's (below). The table stays and the probe changes. With the limits alone `exec` ended by `SIGABRT`, probably because the new program did not fit in them; recorded, no verdict |
| 5 | `F_DUPFD_CLOEXEC`: `EINVAL`. `dup(2)`: `EMFILE` | The table's row is filled in |
| 6 | At most 513 MiB used, so next to no overshoot. On Apple silicon the refusal came already at 267 to 379 MiB. **There 1 MiB blocks in the form that returns an error ended without an answer,** at a footprint of 273 MiB. What is mapped before the limit: 392 GiB on Apple silicon, 33 GiB on Intel | Open until the cause is known (below) |
| 7 (b) | Ended by `SIGXCPU`; the control was still running after 15 s | Passed |

**Why a child's start answers `ENOENT`.** Rust starts a child through `posix_spawnp`. When the kernel refuses, that function looks at the program's file with `stat`, and our profile refuses that too. In the C library of every macOS 15 release published (15.0 to 15.6) it then answers `ENOENT` whatever the kernel said; the newest source keeps the kernel's error (*read*). That fits all three arms. It was not proved by a run. Two things follow:

- **"Any refusal" is not enough here.** `ENOENT` is also the answer for a file that is missing, and it hides which barrier refused. So the probe makes the file's metadata readable, and the kernel's own error shows.
- **The rule against a child was never tested alone.** `/usr/bin/true` is refused twice, as a child and as another program. The worker's own file is not: the profile allows it to be read and executed, so only the missing `process-fork` can refuse a child made from it. Probe 4 starts that one too.

**Probe 6 on Apple silicon.** rust-core-dev looks for the cause first. The ruling then depends on how the program ended, which the job did not print:

- **By Rust's message about a failed allocation:** the limit held, and only the program's report of its count failed. The probe then sets aside what the report needs before it fills the memory. The criterion stays.
- **In any other way,** `SIGKILL` included: it comes back here.

The early refusal is no fault of the confinement, but a large document may fail on Apple silicon that is read on Intel. Probe 11 has to show whether real documents fit.

### 9. The second run, and what was ruled on it

**Run 53061387099 at a40b028** (2027-01-01): macOS 15.8.3, Apple silicon and Intel, an administrator's account, system integrity protection off on both. No probe hit its time limit, so none ran beside the next.

**The confinement holds on both images:** probes 0 to 7 (b) and 14 pass, the signals of probe 13 too, and form 1 of the line for `/` is enough. **Two things do not hold yet, and for both a way without a package and without `unsafe` is ruled here. Neither has run on a Mac.**

| Probe | Found, the same on both images unless it says otherwise | Ruling |
|---|---|---|
| 1 | The lookup works under `(allow default)` and with `mach-lookup` denied. It fails with `network*` denied, with both denied, with the limits alone and under our profile, each time with the lookup's own error | Passed. This macOS looks names up through a socket, so both barriers stop it |
| 4, 5 | The kernel's own errors: 1 and 35. The worker's own file cannot be started as a child either. Without the added line `ENOENT` again | Passed. The explanation in §8 is confirmed |
| 6 | Refused at 243 to 513 MiB. The 1 MiB case on Apple silicon ends in order, now that the program allocates nothing for its report | Closed. How the first run's program ended was not printed, so that its own report was the cause is an inference |
| 8 | **All 10 confined aborts on each image left a report with 8-byte pieces of the marker in registers.** So did all 10 memory faults, with the whole marker of 64 bytes | The broken stderr (§5), before any package |
| 9 | **A foreign descriptor in 389 of 1,000 starts on Apple silicon and 559 on Intel,** beside five that every start has: 9, 131, 140, 143 and 146 | The closing step (§1). The five come from the runner (below) |
| 10 | Needed: `process-exec` of the worker, the read of `/`, `sysctl-read` of `hw.` Not needed on either: all file reads and mappings of the draft, and `signal` | They go (below) |
| 12 | `scutil` and `pbpaste`: proved both ways. `dscacheutil` answers with `mach-lookup` denied. `launchctl submit` ends with 1 also under `(allow default)` | New controls (§7) |
| 13 | `sysctl` fails with the rule too, because it asks for the value's format first | The proof turned round (§7) |
| 14 | Everything below `/` is refused. `/` itself shows only the names every Mac has | Passed |

**Probe 8 is not the test program's fault.** At the moment of the abort it does not compute in a loop, but it holds eight values from the marker that it uses again afterwards, so the compiler keeps them in registers. That is a hard case on purpose. A parser mostly holds addresses and lengths there, but it also compares and copies text in pieces of 8 bytes, and nothing rules out that such a piece is still there. So the test stays as it is.

**Probe 9: two things were seen at once.**

- **The five that every start has** were open in the test program before it started anything, because the runner handed them on. They were in the quiet count too, and the 389 and 559 are counted beyond them. An app that is started from a terminal or an editor can get such descriptors as well.
- **The rest is the gap.** Rust's library makes a pipe and a socket on macOS first and marks them afterwards (*read*, for both). The load makes this far more frequent than it will be in the app, and that is no comfort: one is enough.

**A leaked descriptor matters.** The profile and the limits are asked when something is opened, not when an open descriptor is used (*read* for the limits; *unverified* for the profile). A subverted worker could then read an open note, write to an open file or the index, and from P4 on use a connected socket, which would break the network rule itself. A lock around every start and every pipe of ours does not help, because the system's web view and other libraries open theirs without it.

**Probe 10: the lines go, with integrity protection off or not.** Why a program starts without the reads was not looked into. Integrity protection adds checks on system files and programs, and it is *unverified* that it changes nothing here. If the session on a real Mac with protection on shows that a worker does not start, **the lines of the first draft may come back one by one, without an amendment,** each with a comment that names the macOS version and the run. Until then such a Mac has extraction off, which is the safe side.

**The review of a40b028 (code-reviewer):**

| Point | Ruling |
|---|---|
| S1: probe 1 counts any failure as a refusal | Accepted for the code. This run is not affected: each refused lookup answered with its own error |
| S2: a wider form for `/` is taken quietly | Accepted: three tries for each form, and the job fails if the form is not the one in `worker.sb` or differs between the images |
| S3: a probe past its limit goes on beside the next | Accepted. This run is not affected |
| N1: this head needs a full `ci` run before it merges | Accepted |
| N2: count only memory faults that ended by signal 11 | Accepted. In this run all did |
| N3, N4, N5 | Accepted |

### 10. The third run: what it proves, and what stays open

**Run 53172286110 at ac04312** (2027-01-01): macOS 15.8.3, Apple silicon and Intel, an administrator's account, system integrity protection off on both, Rust 1.92. All 13 tests passed on both. Only the probes ran, no other job of `ci`.

**Both rulings of §9 work on macOS,** without a package and without `unsafe`.

| Probe | What the run proves, on both images | What stays open |
|---|---|---|
| 0, 14 | Form 1 for `/` is enough. Everything tried below `/` is refused; `/` shows the names every Mac has, and with the limits not even those | Other versions of macOS |
| 1, 2 | TCP, UDP, a name lookup and `curl` are refused, each with its control | Nothing for this macOS |
| 3, 4, 5 | Files, programs and duplicates are refused with the errors of the table, by each barrier alone and by both | Nothing for this macOS |
| 6 | Memory ends at 309 to 385 MiB on Apple silicon and 471 to 512 MiB on Intel: next to no overshoot | Whether real documents fit, above all on Apple silicon (probe 11) |
| 7 | (b): the CPU limit ends a worker | (a), (c) and (d): the deadline, and a supervisor that dies. They need the product code |
| 8, the two ordinary crashes | **No report from 10 workers on each image,** five for each crash. All ended by `SIGPIPE`. The controls before and after left one, and so did the same worker with a readable stderr | The product's worker; an abort without a message (§5, point 3). A report that could not be read would have counted as none (the reviewer's S1); each worker's end by `SIGPIPE` speaks against it |
| 8, the memory fault | **A report in 10 of 10 on each image, each with the whole marker** | The owner's answer. A real bad access: here the signal came from outside, and a real one's report may have other fields, such as the address |
| 9 | Through the closing step **0 of 1,000 starts** had a foreign descriptor; without it 375 on Apple silicon and 550 on Intel. No variable arrives. The process id stays. The worker's check refuses a foreign descriptor and a readable stderr | 0 of 1,000 is below about 3 in 1,000, and no proof. 375 and 550 say that the test hits the gap, and are no rate for the app |
| 10 | Each line of the profile is needed | The refusals of §6, which need the product code |
| 11 | Not run | All of it: the real readers |
| 12 | `scutil`, `pbpaste` and the lookup tool fail for want of the rule. A program started through `launchctl` does not start | Whether our profile alone stops `launchctl` (§7) |
| 13 | Signals are refused. `kern.hostname` cannot be read | That `hw.ncpu` can be read under our own profile was not tried, so there the refusal of `sysctl` may have another cause (it has: §11). The arm with the one denial is sound |

*A label in the log is wrong:* "descriptor 131 handed on". 131 is one of the runner's own five, so the deliberate one got 132. The step closes both, and the check and `lsof` list both, so the result holds (code-reviewer).

*The closing step costs* 3.4 ms for each start on Apple silicon and 6 ms on Intel. From the start to the end of the worker's checks it is 15 and 33 ms (medians of 20).

**How much text a report held.** Counted in both logs:

| Crash | Apple silicon | Intel |
|---|---|---|
| Memory fault, confined, 10 runs each | 64 bytes, in `x21` to `x28` | 64 bytes, in `r12` to `r15`, `rbx`, `rcx`, `rdx`, `rsi` |
| Failed allocation, unconfined control | 56 bytes | 16 bytes |
| Stack overflow, unconfined control | 48 bytes | 8 bytes |

- **64 bytes is no ceiling. It is the whole marker,** which the test program keeps in eight registers on purpose. Nothing larger was there to be found.
- **The ceiling is a calculation:** every ordinary register full of text. That is 29 registers or 232 bytes on Apple silicon, and 15 or 120 bytes on Intel. With the registers that hold addresses, which a wild jump or a bad address can fill with text too, it is 272 and 144.
- **The calculation rests on a report listing no vector registers.** Text is often copied through them, and they would add 512 bytes on Apple silicon and at least 256 on Intel. This run's log did not show which fields a report has. The fourth run printed them, and there are none (§11).
- No piece of 8 bytes or more was found outside the registers, in any report that was searched. The marker was on the stack and on the heap each time.
- **How often a real fault would have document text in its registers was not measured.**

**What a hosted Mac cannot show, and the session on a real Mac must** (§7): system integrity protection on; a standard account; the app started from `/Applications` and from the folder it was downloaded to; whether a report is offered for sending, and what it holds then. **What hosted Macs can show and have not yet:** the product's worker with the probes that need it (7, 10, 11), a real bad access, and other versions of macOS.

### 11. The fourth run: what a report lists, and the third run again

**Run 53180789515 at e705ba8** (2027-01-01): macOS 15.8.3 (24H241), Apple silicon and Intel, an administrator's account, system integrity protection off on both. All 13 tests passed on both, and the whole of `ci` ran and is green.

**A report lists no vector registers.** The fields under `threadState` of the crashed thread, printed by name and length for one report of a memory fault on each image:

| | Apple silicon | Intel |
|---|---|---|
| Ordinary registers | `x`, 29 items: 232 bytes | `rax`, `rbx`, `rcx`, `rdx`, `rdi`, `rsi`, `rbp`, `r8` to `r15`: 120 bytes |
| Registers that hold addresses | `fp`, `lr`, `sp`, `pc`, `far` | `rsp`, `rip`, `cr2` |
| Both together | **272 bytes** | **144 bytes** |
| The rest, which holds no data of the program | `cpsr`, `esr`, `flavor` | `rflags`, `err`, `trap`, `cpu`, `flavor` |

- So the calculation of §10 holds **for this version of macOS.** Another version can list more, and the probe prints the names again.
- **No other field of these two reports held a piece of the marker,** the first line and the fields' names included.

| Probe | The fourth run, on both images |
|---|---|
| 8, the two ordinary crashes | No report from 10 workers on each image, five for each crash; all ended by `SIGPIPE`. Every control left one, and so did the worker with a readable stderr. With the third run: none from 40 workers |
| 8, the memory fault | A report in 10 of 10 on each image, each with all 64 bytes, in the same registers as before. New: the control after the ten left one too, and at the end no report of the probe was left over that had come late or could not be read |
| 9 | 0 of 1,000 starts through the closing step had a foreign descriptor; 353 on Apple silicon and 517 on Intel without it. The deliberate one is now looked for by its number, 132 |
| 10 | The same five lines are needed, each now tried three times |
| 13 | **Under our profile `/usr/sbin/sysctl` cannot read `hw.ncpu` either,** because it asks for the value's format first. So its failure on `kern.hostname` there says nothing about that name. The proof is the arm with the one denial, where `hw.ncpu` is read and the name is not. That our profile hides the name follows from its `deny default` and is not shown by a run of its own |
| The others | As in the third run. Memory ends at 305 to 383 MiB on Apple silicon and 471 to 512 on Intel. The closing step costs 4 and 5 ms |

**Still not tested:** a real bad access, since the signal still comes from outside; system integrity protection on; a standard account; the product's readers; and the rest that §10 leaves open. **The run changes nothing in the question to the owner** but the caveat that it takes away.

### Consequences of the amendment

- **Positive.** Extraction becomes possible on macOS without `unsafe`, without a new package and before Serat can sign. The block on the network no longer rests on one mechanism.
- **Negative.** The profile language is undocumented, so a macOS update can break it. The failure is safe: extraction is off, with the reason, until Serat is updated.
- **Negative.** Each worker costs two more program starts and about 60 system calls, and a shell stands in the chain. NFR-PRF-09 has no macOS figure yet. Probe 11 records the time from start to `Hello`.
- **A Mac App Store edition is not possible with this,** because an app in the App Sandbox cannot apply a second sandbox to a child (*unverified*). None is planned.
- The profile's text is pinned by a digest beside the extractor versions, like the Linux allow-list (NFR-SEC-03).

### Objections recorded for the amendment

rust-core-dev has not read it yet and owes that. test-engineer read §7 on 2026-12-31, by reading alone, and objected that several probes could pass for the wrong reason. **All of it is accepted, with two changes:**

| Objection | Ruling |
|---|---|
| "Refused" without the exact error lets a missing file or a lost network pass | Accepted. One table of errors for each barrier; the control runs before and after. A name lookup has no error number, so it gets the one-rule proof |
| No probe for system services | Accepted: probe 12. Added to it: a program started through `launchd`, which may need no `mach-lookup` |
| No probe for signals, an unnamed `sysctl`, or the home folder by its other path | Accepted: probe 13 and probe 3 |
| Probe 6 can pass with memory far over | Accepted: random data, more sizes, a bounded control, the kind of end. *Changed:* `time -l` stays, because it prints the peak footprint as well; it is checked against the program's own count |
| Probe 8 does not show that its search finds anything | Accepted: a planted value, a control afterwards, a least length. *Changed:* 4 bytes only in registers and 8 elsewhere, because 4 would be found by chance in a long report. Added: a real register value |
| Probe 9 hardly ever meets the gap | Accepted: 1,000 starts under load, a deliberate leak, and a control for the timing |
| Probe 10 has no verdict on lines and does not say how refusals are provoked | Accepted: both are stated |
| Probe 7 does not look at the signal | Accepted |

The strongest objection is the architect's own: the main tool is deprecated and was judged by its source, its users and memory. One run since then supports it in part (§8). The answer is that the second barrier does not use it, that the worker trusts neither until it has tried both, and that nothing ships before the probes pass.

### Amendment tested against

- **Read:** `time.c` of Apple's `shell_cmds` (`main`); Apple's `xnu` (branch `main` on 2026-12-31: `kern_resource.c`, `kern_descrip.c`, `kern_fork.c`, `kern_exec.c`, `kern_exit.c`, `uipc_syscalls.c`, `vfs_syscalls.c`, `vm_map.c`, `kern_memorystatus.c`, `task.c`; and `kern_resource.c` of the versions 7195, 8019, 8792, 10002 and 11215); `taskpolicy` in `system_cmds` (`main`, and its manual page in seven older versions and in 1039, which is macOS 26.0's); the Swift package manager's `Sandbox.swift`; Chromium's `common.sb`; `rustix` 1.1.7; the crates.io entries of `libproc`, `signal-hook` and `birdcage`.
- **This repository** at f515e8d: `process.rs`, `child.rs` and `windows.rs` of `serat-extract`, and `sandbox.rs` and `worker.rs` of `serat-extract-worker`.
- **Read for §8** on 2027-01-01: the two logs of run 53047859924 and the probes at c2f57da; `posix_spawn.c` of Apple's `Libc` as released with macOS 15.0 to 15.6, and its `main`; `exec.c` as released with 15.6; the process code of Rust's standard library (1.101, not the pinned 1.92).
- **Read for §9** on 2027-01-01: the three logs of run 53061387099 and the probes at a40b028; `signalvar.h`, `kern_sig.c` and `kern_exit.c` of `xnu` (`main`), `sys_generic.c` and `sys_pipe.c` of 11417.140.69; `abort.c` of `Libc` 1698.140.3; `signal-hook` 0.4.7 and `signal-hook-registry` 1.4.9 from crates.io; how Rust's library (1.101) makes pipes and sockets; `exec.def` and `variables.c` of Apple's `bash` 3.2 (`main`). **Tried on Linux:** the broken stderr with Rust 1.92, and the closing step with bash 5.2, with `exec` and with `exec -c`.
- **Read for §10 and the owner's question** on 2027-01-01: the two logs of run 53172286110 and the probes at ac04312; `threadsignal` in `kern_sig.c`; `signal-hook-registry` 1.4.9; the worker's dependency tree for both kinds of Mac and the sources of its packages, searched for `unsafe` and C; the RustSec database of 2026-12-30. **Tried on Linux:** a stack overflow with `SIGSEGV` ignored, with Rust 1.101 and not the pinned 1.92.
- **Read for §11** on 2027-01-01: the two logs of run 53180789515, its list of jobs, and what changed in the probes from bfe4c51 to e705ba8.
- **Not done:** the architect ran nothing on a Mac, and no manual page of `sandbox-exec` could be read. No crash report was seen whole. Answer B of the question was not tried anywhere.

### Brief for rust-core-dev

Three changes, in this order. Each cites #259, NFR-SEC-03 and this amendment. No package is added; `rustix` gets a macOS entry in `serat-extract-worker`.

1. **The probe job, before any product code** (with test-engineer). This is task #445. `macos-machine-checks` with probes 1 to 6, 8, 9 and 12 to 14, part (b) of 7 and the lines of 10, using `serat-extract-spike` and the profile from a file, both limits and profile switchable by argument. The rules under *What counts as an answer* come first: a probe without its controls is not finished. Everything is safe Rust; `rustix` has `kill_process` and the call that unmarks a descriptor. It answers whether the profile starts a Rust program at all, what the smallest profile is, the overshoot and the crash reports. **After the first run** (§8): the order of forms for `/`, probes 1 and 4 as changed, probe 14, and the signal and stderr of every program in probe 6 that ends without an answer. `openat` needs the feature `fs` of `rustix`, and no package. **After the second run** (§9): the closing step with `exec -c`, started in `/`, and the environment in probe 9, all three before the next run on a Mac; the broken stderr and the third draft of the profile, in the test program; probes 4, 8, 9, 10, 12 and 13 as changed; the points of the review. **Stop and come back here** if a forbidden line of §1 is needed; if anything below `/` is readable; if a name is found with the network and the services denied; if the profile answers with another error than the table; if probe 6 passes 512 MiB of overshoot; if a report holds a piece of the marker, or a crash of probe 8 does not end by `SIGPIPE`; if a descriptor leaks; if the program at the end has a variable; if `/dev/fd` cannot be read with the line of §1; or if a tool of probe 12 reaches its service or gets a program started.
2. **The confinement, behind `macos-workers`.**
   - `serat-extract/src/process.rs`: on macOS `start` builds the command of §1, with the closing step and the broken stderr, and `limit_memory` does not refuse, because the worker sets the limit. The profile is a file beside it, taken in with `include_str!`. A worker that ends before `Hello` is `ConfinementUnavailable` with the exit code in the `detail`.
   - `serat-extract-worker`: a file for macOS under `src/sandbox/`, called by `confine`, which does §1's attempts and limits in that order. `Unconfined` gets the name of the step.
   - `tests/switch.rs` covers the new feature as it does `windows-workers`.
   - Linux and Windows behave as before.
3. **The tests:** all probes of §7 against the real code, those of 7, 10 and 11 that the first change left out included, the digest of the profile, and one test for each refusal of §6 that asserts the `detail` and that no process is left.

**After the third run** (§10): print the names of the fields under `threadState`, without values, in the next run. *Done* (§11).

Done when the job is green on both images. The run numbers are then recorded here by the architect. The feature stays off.
