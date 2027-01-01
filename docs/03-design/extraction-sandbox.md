# Extraction sandbox

**Status:** spike result (task #244). Linux is implemented and tested. Windows is implemented (task #258), its hosted run is green, and it is **not accepted until the conditions of ADR-0024 Amendment 9 are met** (proposed). macOS is ruled in ADR-0024 Amendment 10 (proposed, task #259); nothing of it is built. Its probes ran twice on hosted Macs; the findings are in §8 and §9 there.
**Serves:** NFR-SEC-03, NFR-REL-03, FR-BIN-05, FR-BIN-06, FR-BIN-07, NFR-PRF-09. **Honours:** ADR-0004, ADR-0024, C-02. **Threats:** T-03, T-06.
**Code:** the PDF parser in `crates/serat-extract-worker` (`pdf`, the protocol loop `worker`, the `serat-extract-pdf` binary, `tests/pdf.rs`; task #257); the CSV reader beside it (`csv`, the `serat-extract-csv` binary; its tests are `crates/serat-extract/tests/csv.rs`; task #292); the DOCX reader (`docx`, the `serat-extract-docx` binary, `crates/serat-extract/tests/docx.rs`; task #307); the PPTX reader (`pptx`, the `serat-extract-pptx` binary, `crates/serat-extract/tests/pptx.rs`; task #320); the EML reader (§EML; task #324); the EPUB reader (`epub`, the `serat-extract-epub` binary, `crates/serat-extract/tests/epub.rs`; task #323); the child's confinement in `crates/serat-extract-worker` (`sandbox`, the `serat-extract-spike` child, `tests/sandbox.rs`); the parent in `crates/serat-extract` (`child`, task #256; `windows`, whose probes are `windows_tests` and `tests/windows.rs`, task #258).

## What the spike shows

This section is about Linux.

The child confines itself, reads one inherited descriptor (fd 0) to its end and writes stdout. The parent puts the memory limit on it before sending any input, and kills it on the clock. The tests show that `openat`, `socket`, `connect` and a read of any other descriptor each kill the child, and that the same calls succeed in an unconfined control arm.

The supervisor is `serat-extract` (ADR-0024, task #256). It speaks `contracts/extractor.rs`, puts the memory limit on the child, keeps the clock and spawns every worker from one thread that outlives them, which `PR_SET_PDEATHSIG` needs. `run` and `ExtractError` are now test support only (`crates/serat-extract-worker/tests/parent/mod.rs`), for the sandbox's own tests. Run through a link named `serat-extract-<format>`, the spike child speaks the protocol and stands in for a worker in the supervisor's tests; no format is parsed by it; the PDF worker is described in [Formats](#formats). The allow-list is pinned beside the extractor versions (`a_changed_allow_list_requires_a_look_at_every_extractor_version`, ADR-0024 Amendment 1 §2). On Linux the supervisor also runs each worker at niceness 10 (ADR-0024 decision 4 item 2). On Windows a worker is created at below-normal priority (#258). No worker runs on macOS yet, and the lowered priority there is owed with its confinement (#259).

## Three operating systems

| | Linux (run) | Windows (built; hosted run green) | macOS (ruled, not built, two rulings of the second run not tried; ADR-0024 Amendment 10) |
|---|---|---|---|
| Network | seccomp allow-list: `socket`, `connect` and `io_uring_setup` are not on it | AppContainer with no capabilities, applied by the parent when it creates the process and checked on the token by both sides. A job object and a restricted token **do not block the network**. The block holds with the firewall's profiles off. With its service stopped it is unmeasured, so the parent finds `mpssvc` and `BFE` running before each worker or starts none: built, **its hosted run pending** (ADR-0024 Amendment 9 §5) | `/usr/bin/sandbox-exec` with a deny-by-default profile, started by the parent; and `RLIMIT_NOFILE` = 0, set by the worker, so that it can make no socket whatever the profile does. The worker tries both before `Hello` |
| Files | no `openat`; `read` on fd 0 only; `write` on fds 1 and 2; anonymous `mmap` only | the same AppContainer, with its own folder made read-only; three standard handles and no other. No `CreateRestrictedToken` (Amendment 9 §1) | the same profile, allowing only the names in `/` and the list of the worker's own descriptors; `RLIMIT_NOFILE` = 0 refuses every new descriptor. Foreign ones did leak in at the start (probe 9), so a step before the sandbox closes them and the worker checks it |
| New processes | no `clone`, `fork` or `execve` | `JOB_OBJECT_LIMIT_ACTIVE_PROCESS` = 1 | the same profile, which allows one `exec`, of the worker; `RLIMIT_NPROC` = 0 |
| Memory | `RLIMIT_AS`, set by the parent with `prlimit` and again by the child with `setrlimit` | `JOB_OBJECT_LIMIT_PROCESS_MEMORY`, a limit on committed memory, on a job the child is created inside, suspended | `RLIMIT_AS`, set by the worker to what is mapped already plus the limit, and tried before `Hello`. An overshoot of up to 512 MiB is accepted. Both runs found next to none |
| Wall clock | parent: deadline, `SIGKILL` | parent: deadline, then the job is terminated | parent: deadline, `SIGKILL` |
| Parent dies | `PR_SET_PDEATHSIG` | `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` | the child sees EOF or `EPIPE`; one that computes is ended by `RLIMIT_CPU` |
| Crash dumps | `PR_SET_DUMPABLE` = 0 and `RLIMIT_CORE` = 0 | `JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION`. **It does not keep a dump from being written.** On a hosted runner with full dumps switched on (`LocalDumps`), the confined worker's crash left a 16 MB dump holding the marker text it had read (run 52895720093). In two hosted runs an error mode, inherited by the process, kept every dump from being saved, also with dumps switched on. That each worker sets it for itself is proposed. **It is not built and needs the owner's yes.** Whether Windows still makes a report is open, because no hosted run could show it, and no Windows release may extract before it is shown to work (ADR-0024 Amendment 9 §4) | `RLIMIT_CORE` = 0; the system crash reporter writes a report after an abort, and it held pieces of the test document in registers. So the worker is made to end by `SIGPIPE` before it aborts, for which there is no report (Amendment 10 §5; tried on Linux only) |
| Cannot enforce | a share of the CPU; resident memory (the cap is on address space); a total over several workers; anything against a kernel flaw. A kill does not say which call caused it (the audit log does) | a system-call filter: the child can still call any Win32 function its token permits, and read what `ALL APPLICATION PACKAGES` may read | resident memory: the cap is on address space, and what the allocator reserved before it can still be filled. `sandbox-exec` is deprecated and its profile language undocumented (recalled, unverified). A child using `com.apple.security.inherit` gets the app's rights, network included once P4 adds it, so inheritance is not usable |

The workspace forbids `unsafe`, so each platform needs a maintained crate with a safe API. On Linux these are `seccompiler` and `rustix`. On Windows it is `win-custody`, pinned to 0.1.7, with `windows-service`, pinned to 0.8.1, for the service check; the owner allowed both on 2026-12-31, for this sandbox only (ADR-0024 Amendment 9 §3, with what speaks against `win-custody` and how it is kept up); macOS needs none beyond `rustix`, unless the crash-report or memory probe fails (Amendment 10 §3 and §5). Where no safe wrapper exists, an ADR must rule on the exception (ADR-0024 decision 5).

### Why `seccompiler`

It is pure Rust with one dependency (`libc`), maintained by the rust-vmm project for Firecracker, and Apache-2.0 OR BSD-3-Clause. Rejected: `libseccomp` (bindings that need the C library at build and run time), `extrasafe` (a layer of preset rules over `seccompiler`, more than this list needs) and `syscallz` (also over the C library). Landlock restricts paths, which a worker that opens nothing does not need; see the first finding below for when it would.

## Formats

| Format | Read | Not read |
|---|---|---|
| PDF | The text operators of each page and of the form XObjects it draws, mapped to Unicode by the font's `ToUnicode` map or encoding. One `para` block per page that has text, located `p:n` (a page past 64 KiB of text is split under one locator); the page count; `needs_ocr` when no page has text; the title, author and dates of the information dictionary, in `Done::meta` (ADR-0024 Amendment 2 §1; kept in the cache only; over-long text is cut, and a date that cannot be read is left out). An invisible (OCR) text layer is read like any other. A file encrypted with an empty user password is read | Text in a font with no mapping to Unicode, above all a composite (`Type0`) font, Identity-H/V or a CJK CMap such as `90ms-RKSJ-H`, with no usable `ToUnicode` map: it is left out and the result is `truncated`, so it is not read as absent; so is a code that a partial map does not cover. Images (no OCR); form fields; annotations; the outline; XMP, and the rest of the information dictionary; byte or character offsets, which the contract's locators do not carry. Word and line breaks are inferred from the text operators, not measured from glyph widths, and follow content-stream order |
| CSV, TSV | RFC 4180 records, UTF-8, a byte-order mark stripped, CRLF or LF. The delimiter (comma, semicolon, tab or pipe) is found from the first 64 KiB, never from the file name. One `table` block per run of at most 50 records, fewer where the text would pass 64 KiB or the cells 16,384, located `A1:D50`; record 1 is in the first block, header or not. Cells are text, in `rows` and, tab-joined, in the block text; a control character becomes a space. A record too large for one block is split into text-only blocks under its own locator, with no `rows`. An unterminated quote takes the rest of the file as its cell. A run of records with only white space gets no block; its rows are still counted. A comma that only stands between digits is taken for a decimal mark if a semicolon, tab or pipe splits as well | Other encodings: a UTF-16 file is `unsupported`, and bytes that are not UTF-8 are replaced and the result is `truncated`. No `Done::meta`, no page count |
| DOCX | The main document part and, for heading levels, the styles beside it. One `heading` block per paragraph with an outline level, its own or its style's (`heading 1` to `heading 9` by name); `para` blocks of at most 50 paragraphs and `table` blocks of at most 50 rows (cells tab-joined, no `rows`; a nested table is text of its cell), fewer where the text would pass 64 KiB. Each is located `sec:n` and carries its `heading_path` (entries cut at 256 bytes). A heading inside a table or text box begins no section (one inside a content control does begin one; ADR-0024 Amendment 4). Text boxes are read once, from the choice and not the fallback. The title, author and dates of the core properties, in `Done::meta` | Images and embedded objects, headers, footers, footnotes, comments, list numbers, deleted and moved-away text, field codes. UTF-16: such a main part is `unsupported` |
| XLSX | The workbook, its worksheets (hidden ones too), the shared strings and the number formats. `table` blocks of at most 50 rows, fewer where the text would pass 64 KiB or the cells 16,384, located `Sheet!A1:D50` from column A, empty rows and columns counted; a row too long for a block is text alone. Shared and inline strings, numbers as written, booleans, error texts; a formula's cached value, never evaluated. A number in a date format (built-in 14 to 17 and 22, or a custom code with a year, month or day) is an ISO date; in a time format (18 to 21, 45 to 47, or hours and seconds only) under a day it is `HH:MM:SS` text. `page_count` is the number of sheets. No two sheets have the same name in the locators: a repeat gets `~2` and so on (ADR-0024 Amendment 5, ruling 6). The title, author and dates of the core properties, in `Done::meta` | Formulas, chart sheets, comments, headers, footers, defined names, pivot caches, images, other number formats, the East Asian built-in formats, ids 27 to 36 and 50 to 58, unless the file defines them (such a cell stays a number and the result is not `truncated`) |
| PPTX | For each slide of the presentation's list, in its order: the title placeholder (`title`, `ctrTitle`) as a level-1 `heading` block, then one `para` block of the text of the other shapes in the order the slide lists them, groups included (paragraphs one to a line, table rows one to a line with cells tab-joined, no `rows`), and after a blank line the text of its notes slide. Both are located `s:n`, slides counted from 1 (the presentation's `firstSlideNum` is not applied); a hidden slide is read like any other, with its notes, and nothing marks it; the body block's `heading_path` is the title (cut at 256 bytes). A block past 64 KiB is split under one locator. `page_count` is the number of slides listed. The title, author and dates of the core properties, in `Done::meta` | Slides the presentation does not list; slide masters and layouts; slide number, date, header and footer placeholders; charts and SmartArt (diagram parts); embedded objects, pictures and other media; alternative text; comments. A fallback that repeats its choice |
| EPUB 2 and 3 | The XHTML items of the spine, `sec:n` (§EPUB) | §EPUB |
| EML | RFC 5322 with MIME: header text and body parts, `sec:n` by MIME part (§EML) | §EML |

CSV failures: a UTF-16 file is `unsupported`. Memory is the other one. A record is held whole, a cell at about its own size and each cell boundary at some 8 bytes, and buffers double as they grow, so under the default 512 MiB cap one quoted cell of about 90 MiB, or one line of about 40 MiB of commas, aborts the worker: a cached `crashed`, which the contract allows, tried again when the limits change. Nothing of that file is kept. The same holds for a quote left unclosed early in a large file, since the rest of the file is then one cell: one stray character can lose all of its text.

DOCX failures: a password-protected file (an OLE compound file, as is an old `.doc`) is `encrypted`; a zip with no Word document, or one compressed by a method that is not read, is `unsupported`; a broken zip, a failed checksum, XML of the main part that does not parse, a document type declaration, an entity XML does not predefine and nesting past 256 are `malformed`. A UTF-16 main part is `unsupported`. The main part is inflated as it is parsed and no further than 64 MiB; the styles, the package relationships and the core properties no further than 4 MiB each. The result is `truncated` when the main part or the relationships pass their cap, and when the styles are not all had (past 4 MiB, more than 16,384 of them, broken or UTF-16: then headings may read as paragraphs). A cut or unreadable core properties part costs the metadata and never sets the flag.

XLSX failures are DOCX's, with a binary workbook (`.xlsb`) and a zip with no workbook `unsupported`. A worksheet and the shared strings are each inflated no further than 64 MiB and all worksheets together no further than 256 MiB; the workbook, relationships, styles and core properties 4 MiB each. The result is also `truncated` past 1,024 sheets, row 1,048,576, column 16,384, 1,048,576 shared strings, 128 KiB in a cell, 1 MiB of text in a row, 255 bytes of a sheet name or 65,536 cell formats or custom number formats; for a row or sheet out of order or missing; for a reference to a shared string that is not there (an empty cell); and when the styles are not all had (dates then stay numbers).

Entry names are not checked: a duplicate name is accepted and the last one wins, and an absolute name or one with `..` is only a name, since nothing from the archive reaches a filesystem (ADR-0024 Amendment 4 §5).

PPTX failures are those of DOCX (above), with the presentation as the main part: a package with no presentation is `unsupported`. The ceilings are constants of the worker, so changing one bumps the PPTX version: 10,000 slides (`page_count` still counts them all); 1 MiB of text for one slide, title, body and notes together; `ppt/presentation.xml`, each relationships part and the core properties 4 MiB inflated; one slide or notes part 64 MiB; and 256 MiB for all slides, their relationships and notes together, since a presentation may name one part as many slides. Passing one sets `truncated`, as does a listed slide or a named notes slide that is not there; a cut core properties part costs only the metadata. Relationships are followed one step, from the presentation to a slide and from a slide to its notes, so a loop of them is never walked. Entry names are as for DOCX. No media part is opened.

### EPUB

**Read:** `META-INF/container.xml`, the package document it names (the first `rootfile` of the package type, or else the first), `META-INF/encryption.xml`, and the XHTML items of the spine in its order. The blocks are located `sec:n`, the item's position in the spine from 1; `linear="no"` items are read like any other, and an item that is not read keeps its number (ADR-0024 Amendment 2 §2). Each heading `h1` to `h6` outside a table is a `heading` block of that level, and the text up to the next one is a `para` block: one paragraph, list item or `div` to a line, `br` a new line, table rows one to a line with cells tab-joined and no `rows`, a nested table as text of its cell. White space collapses as HTML's does, except the line breaks of `pre`. `heading_path` is the enclosing headings of the same item (entries cut at 256 bytes); in an item with no heading it is the item's `<title>`, which is not otherwise a block. HTML's named entities are decoded, from a table of the worker's own made from the WHATWG list (quick-xml's is wrong for hundreds of names). Soft hyphens are removed, since they would split a word for search. A document type declaration is passed over and never fetched. Metadata, in `Done::meta`: the first `dc:title`, every `dc:creator`, the first readable `dc:date`, and `dcterms:modified`. No page count.

**Skipped:** `head` but for the title; `script`, `style`, `svg`, `math`; `nav` elements (a navigation document that the spine lists is read without them) and the NCX; attributes such as `alt`; ruby annotations (`rt`, `rp`), so that the base text stays whole; fonts, images, audio and video, which are never opened; items the spine does not list; manifest fallbacks; `dc:language` and `dc:identifier`, for which `DocumentMeta` has no field. `epub:type` changes nothing, so footnotes and asides are read where they stand, and a fixed-layout book is read like any other. These are not flagged. A spine item that is listed in `encryption.xml` (never decrypted), is not XHTML, is not in the manifest or the archive, or has no `html` root sets `truncated`.

**Failures of the file:** a zip with no container, or no package document, is `unsupported`, as is a UTF-16 container, package document or `encryption.xml`; an encrypted package document is `encrypted`; a broken zip, and in those three XML that does not parse, any document type declaration, an entity XML does not predefine and nesting past 256, are `malformed`.

**Damage to a spine item** (ADR-0024 Amendment 7 §6) costs that item alone: XML that does not parse, a document type declaration with an internal subset (never processed), an entity that is neither XML's nor HTML's, nesting past 256, UTF-16, or an entry that cannot be inflated. Its text before that point is kept, the result is `truncated`, the next item is read, and what it inflated is spent from the 256 MiB. A book that then gives no block at all fails: `encrypted` if any spine item was encrypted, or else with the kind of its first damaged item. A book with neither, such as one of pictures only, is extracted with no blocks.

**Names and references:** Entry names are as for DOCX. A reference is percent-decoded and resolved inside the archive; it is only ever looked up. A reference over 4 KiB names nothing: its item is missing.

**Ceilings**, constants of the worker, so changing one bumps the EPUB version: 10,000 spine items; 4 MiB inflated for one XHTML item, and 256 MiB for all together, since a spine may name one item many times; 4 MiB each for the container, the package document and `encryption.xml`. Passing one sets `truncated`.

### EML

The reader is `eml`, the `serat-extract-eml` binary and `crates/serat-extract/tests/eml.rs` (task #324).

**Read:** the header and MIME parts of one message (RFC 5322, 2045 to 2047, 2231), CRLF or LF, with an mbox `From ` line passed over. Parts are numbered from 1, depth first, the message being 1; containers and unread parts count, and an attached message is one part (ADR-0024 Amendment 2 §2 and Amendment 8). The subject is a level-1 `heading` block at `sec:1` and the `heading_path` of what follows; `From`, `To`, `Cc`, `Date` and `Message-ID` are one `para` block after it. `Done::meta` has the subject, `From` and `Date`; a date with no known offset is its day. Of a `multipart/alternative` the plain text is read, or the HTML if there is none or it is blank once decoded; every other container is read in order. A message attached to the message is read, header first (its subject a level-2 heading), even if marked as an attachment. HTML goes through the EPUB text pass (§EPUB); a reader of its own, before that pass, copes with markup that is not XML. Quoted replies are text like any other. A header charset is honoured; with none, or `us-ascii`, text is UTF-8 or else windows-1252; an unknown one is read as UTF-8. UTF-7 and UTF-32 are not decoded: their label always sets `truncated`.

**Attachments** are never decoded. Every part that has a name, and every part marked `Content-Disposition: attachment` that is neither a container nor an opened message, gives one `para` block at its own `sec:n`, before anything read from it: `Attachment: name (type, n bytes)`, the name `(no name)` if it has none, the size reckoned from the encoded body. So a named inline text file, or a named attached message, is listed and read. A part marked as an attachment is never body text, whatever its type.

**Skipped:** other header fields, `Bcc` and `Reply-To` among them; preambles and epilogues; unnamed inline parts that are not text (inline images); other `text/` types, `text/calendar` among them; the content of `script`, `style` and `title` and every HTML attribute; a `charset` declared inside the HTML. Nothing is decrypted and no signature is checked: of `multipart/signed` the content is read; the parts of `multipart/encrypted`, and an `application/pkcs7-mime` envelope, are not.

**Failures:** a file whose first block has no header field is `malformed`. Everything else gives what can be read.

**Ceilings**, constants of the worker, so changing one bumps the EML version: 1,000 parts, those of an attached message included; 16 MiB decoded for one part and 64 MiB for all; 1 MiB kept of one header block; 64 KiB for one header line (body lines have no limit); 64 parameters for one header field; 1,024 bytes of an attachment's name; a MIME depth of 8, the message being 1; one level of attached message. An attached message that is not transfer-encoded spends nothing from the decoded ceilings, its parts do; one in an encoding that is not read is skipped. A container at the depth ceiling is not opened, so what is in it takes no number. `truncated` is set on passing a ceiling, and for: an encrypted part; a container whose closing delimiter or boundary parameter is missing; a transfer encoding that is not read; bytes that the charset could not decode; and HTML that never ends.

**HTML that never ends:** a comment, declaration or CDATA section then ends at its first `>`, and a tag with an unclosed quote at the first `>` after that quote; a tag the text ends inside, and a `script`, `style` or `title` with no end tag, take the rest of the text. Each sets `truncated`. `<!-->` and `<!--->` are whole comments.

PDF failures: a file that needs a password is `encrypted`; a security handler that is not read, and an object or cross-reference stream that expands past 64 MiB, are `unsupported`; a file with no readable page, and a parser panic, are `malformed`. A page whose content, or a form, passes a bound (64 MiB of content for a page, forms 4 deep, 4096 forms for a page) is left out in whole or part and the result is `truncated`, as is text in an unmapped font. A refused allocation aborts and is `crashed`, and so is one known parser flaw: `lopdf` resolves a chain of indirect stream lengths by unbounded recursion, so a crafted chain of some thousands overflows the stack. The process boundary holds it to that file.

## Dependencies

Third-party parsers in the worker (NFR-SEC-07). The supervisor links none of them. The crates of the confinement itself are under *Three operating systems*.

| Crate | For | Licence | Maintenance (read 2026-12-25) | Transitive |
|---|---|---|---|---|
| `lopdf` 0.48, default features off | PDF | MIT | J-F-Liu/lopdf, on crates.io since 2016; eight releases from June to December 2026 | 55 crates on Linux, 25 of them new to `Cargo.lock`; all permissive and on the `deny.toml` list. Pure Rust: no `links` key and no C build (`miniz_oxide`) |
| `csv` 1.4 | CSV, TSV | Unlicense OR MIT | BurntSushi/rust-csv, on crates.io since 2014; 1.3.0 in October 2023, 1.3.1 in November 2024, 1.4.0 in October 2025 | `csv-core`, `itoa`, `ryu`, `serde_core`, `memchr`; all on the `deny.toml` list. Pure Rust |
| `zip` 9.10.1, default features off, `deflate-flate2` | DOCX, XLSX, PPTX, EPUB | MIT | zip-rs/zip2, the current release; 8.6 has eight RustSec advisories | New to `Cargo.lock`: `typed-path`, `zeroize`, and second versions of `nix` and `constant_time_eq` (`cargo deny` warns). Inflate is `flate2` on `miniz_oxide`, which `lopdf` also uses. Pure Rust |
| `encoding_rs` 0.8 | EML | (Apache-2.0 OR MIT) AND BSD-3-Clause | hsivonen/encoding_rs, Firefox's decoder; already in `Cargo.lock` through Tauri | `cfg-if` and small helpers. Its own `unsafe` for speed; no C |
| `quick-xml` 0.41 | DOCX, XLSX, PPTX, EPUB | MIT | tafia/quick-xml; already in `Cargo.lock` through Tauri | `memchr`. Reads no DTD and expands no entity. Pure Rust |

Default features are off (`lopdf`) because `rayon` starts threads, which the allow-list kills. The encryption crates (`aes`, `md-5`, `sha2` and their like) cannot be switched off.

Rejected: `pdf-extract` (built on `lopdf`, and prints to stdout, which is the protocol's); `hayro-interpret` (a renderer: text would be rebuilt glyph by glyph, with image and font codecs in the process that are not needed for text).

## When the sandbox cannot be set up

Capability degrades and nothing else breaks (design goal 5). The worker reads nothing and reports `ConfinementUnavailable`; on a platform with no implementation the parent does not spawn at all. On Windows the parent refuses first, if any step of creating the confined worker fails. The supervisor then turns extraction off for the session. Asset rows stay indexed, typed and linkable, and they stay `pending`, because this failure is not cached. The index status says that extraction is off and why: `ExtractionStatus::Off` carries a reason and, where there is one, a short `detail` naming what could not be applied (ADR-0024 Amendment 9 §6).

There is no unconfined fallback and no setting that creates one.

## Findings for the contract and the ADR

**Findings 1 and 2 are settled by ADR-0024 Amendment 1 (task #255).** The contract now sends the bytes and has `SandboxViolation`. It adds one rule the spike does not follow: the file is sent only after the worker's `Hello`.

1. **Send the bytes, not the path.** `contracts/extractor.rs` had the worker confine itself and then open `Request::path`. That needs `openat` on the allow-list, which lets a subverted parser read any file of the user's unless Landlock (kernel 5.13 or later) is added. The spike instead streams the file to stdin after the parent has opened it. Proposed: the `Request` line, then the file's bytes, then EOF. The hash check stays. The same design serves all three platforms.
2. **No kind for a sandbox violation.** It mapped to `FailureKind::Crashed`. A `SandboxViolation` kind, cacheable and not limit-caused, keeps a hostile file apart from a bug.
3. **The child runs before the parent's limit lands.** It must not allocate from input until input arrives, which a worker that reads its request first satisfies.
4. **A refused allocation aborts** (`SIGABRT`), so it reads as `Crashed`, as the contract already allows.

## Spawn cost, an input to NFR-PRF-09

One child: spawn, `prlimit`, confinement, an empty input, one line out, exit and reap. 100 iterations, release build, 4 cores of an Intel Xeon at 2.30 GHz, Linux 6.18, as root in a VM. The ranges span repeated runs:

| | p50 | p95 |
|---|---|---|
| Confined | 1.65 to 1.67 ms | 1.82 to 2.13 ms |
| Unconfined control | 1.46 to 1.50 ms | 1.64 to 1.77 ms |

Those runs had the machine nearly idle. Repeated under other builds (load average 5 to 6), the confined p50 stayed between 1.59 and 1.77 ms and its p95 rose to between 3.7 and 4.5 ms, and worse at load 8. The p50 is the steady figure; the p95 is a property of the machine's load.

The synthetic 20k vault has 200 assets (preset `20k`: 90 PDF, 24 DOCX, 20 XLSX, 50 PNG, 16 JPG).

| Children | at p50 (1.67 ms) | at p95 (2.13 ms) |
|---|---|---|
| 200, every asset | 0.33 s | 0.43 s |
| 134, the assets with an extractor | 0.22 s | 0.29 s |

Under load, at a p95 of 4.5 ms, 200 children come to 0.9 s. These are sums of one child after another; the queue runs up to four at once. It is a floor: the spike's binary is 0.6 MB and parses nothing, and a real worker is larger. Against it the confinement adds about 0.2 ms at p50, so process-per-file costs well under a second on this vault.

To repeat: `cargo test --release -p serat-extract-worker --test spawn_cost -- --ignored --nocapture`.

## Rules every format follows

ADR-0024 Amendment 2 (task #284) fixes these, so that a format task decides none of them: what each format counts for its locator, with no offsets (§2); the document metadata it sends in `Done::meta`, with the ceilings (§1; implemented by #287); `Encrypted` as a cached failure (§3); and which change bumps which version (§4).

## Not verified

- aarch64 Linux: the list was run on x86_64 only, and libc's calls differ by architecture and version. A call missing from the list kills the worker, so each target needs the tests run on it.
- Each real parser under this list. A library that starts a thread, reads the clock through a system call or maps a file will be killed, and the list is then reviewed rather than widened by default. `lopdf` (#257) runs under the list unchanged, on x86_64, in debug and release, over the tests' files; fonts and filters those do not use have not been run.
- Debug builds allow `fcntl(F_GETFD)`, which std uses there before closing a file. Release builds do not.

## Follow-up tasks

| # | Task | Owner | Serves |
|---|---|---|---|
| #255 | Amend `contracts/extractor.rs` for findings 1 and 2 (done: ADR-0024 Amendment 1) | architect | NFR-SEC-03 |
| #256 | `[P2/impl]` `serat-extract`: supervisor and cache on this sandbox (done) | rust-core-dev | FR-BIN-07, FR-BIN-08, NFR-REL-03 |
| #257 | `[P2/impl]` PDF worker (done), CSV worker (#292, done), DOCX worker (#307, done), XLSX worker (#314, done), PPTX worker (#320, done), EPUB worker (#323, done), EML worker (#324, done) | rust-core-dev | FR-BIN-05, FR-BIN-06 |
| #258 | `[P2/impl]` Windows confinement: AppContainer and job object (built, the service check included, its hosted run on the merged head pending; `win-custody` and `windows-service` allowed by the owner; pending: the owner's answer on the error mode's `unsafe` line, of which nothing is built, and the desktop session #375) | rust-core-dev | NFR-SEC-03 |
| #259 | `[P2/impl]` macOS confinement, including a memory limit (ruled in ADR-0024 Amendment 10, proposed; the probe job comes first) | rust-core-dev | NFR-SEC-03 |
| #260 | `[P2/impl]` the extraction queue in `serat-index` (ADR-0024 decision 4) | rust-core-dev | FR-BIN-09 |
| #261 | Index status: extraction off, and why | tauri-app-dev | FR-BIN-10 |
| #262 | Ship and sign the worker binaries with the app, **and check that `serat-extract-spike` is never among them**: it opens sockets and files on request. On Windows the uninstaller deletes the `serat.extraction` container profile | release-engineer | NFR-SEC-03 |
