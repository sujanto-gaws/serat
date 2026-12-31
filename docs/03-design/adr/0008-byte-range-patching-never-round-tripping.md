# ADR-0008: Byte-range patching, never round-tripping
**Status:** accepted (design baseline 1.0) · **Date:** 2026-08 · **Serves:** FR-VIW-06, FR-VIW-08, NFR-MNT-03
**Amended:** 2026-12-25, Amendment 1 (task #234): the field-write contract, view undo, the echo rule for view writes, and the RISK-001 ruling. It also serves FR-VIW-05, FR-VIW-07, FR-EDT-08, FR-VLT-06 and NFR-REL-01.
**Amended:** 2026-12-31, Amendment 2 (task #365): view undo with one pane, and a cell edit held at close; the two-pane clause waits for FR-EDT-09.
**Extended by ADR-0016:** the same rule, with no serialiser in the write path, applies to editor saves. They are patch sets against a base hash, never whole documents.
**Source:** Serat Design Description §11, decision ADR-08

## Context
One of ten decisions in the Serat design that would be expensive to reverse. See docs/03-design/architecture.md for the surrounding design.

## Options considered
Parse to an AST, modify, re-emit.

## Decision
A view-originated write replaces the bytes of one field. There is no serialiser in the write path.

## Consequences
Formatting is preserved exactly, so a save is not a diff and git history stays meaningful. Costs the byte-range bookkeeping through the whole indexer, and limits view edits to values — which is a constraint the product wanted anyway.

## Objections recorded
None recorded at baseline.

## Amendment 1 (2026-12-25, task #234): the field-write contract

**Status:** ruled by the architect; the implementing roles have not yet read it (*Objections*, below) · **Serves:** FR-VIW-05, FR-VIW-06, FR-VIW-07, FR-VIW-08, FR-EDT-08, FR-VLT-06, NFR-MNT-03, NFR-REL-01, US-14, RISK-001 · **Honours:** C-01, C-02, C-04, ADR-0001, ADR-0002, ADR-0016, ADR-0020

**Why an amendment and not a new ADR.** The baseline decision stands unchanged: a view write replaces the bytes of one field, and nothing in the write path serialises a note. What follows is the contract the baseline left open. No earlier decision is reversed.

The type sketch and the command shape are in `docs/03-design/architecture.md` §6.3 and §6.4. This record holds the rules and their reasons.

### 1. The request, and what is trusted

A cell sends an **anchor** and a **value**.

- **The anchor** is the vault path, the `base_hash` of the row as it was read, the field key, and the `fields.id` that produced the cell. The id is absent when the note has no such field. A task marker is anchored by its `tasks.id` in the same way (FR-VIW-06 covers both).
- **The value** is what the user typed, or the list of items, or *clear*. The front end never sends encoded YAML or byte offsets.

**An id alone is never trusted.** `upsert_note` deletes and re-inserts, and `fields.id` is a plain `INTEGER PRIMARY KEY`, so SQLite may give a freed id to another field. The index therefore resolves the anchor in one statement that requires the id, the key, the path and `notes.hash = base_hash` together. No row means the anchor no longer names a field, and the write is refused. The lookup itself cannot say why, so **serat-app then reads the file through the vault and hashes it**:

- **The disk hash differs from `base_hash`:** `StaleHash`, carrying the hash just read.
- **The disk hash equals `base_hash`:** `RangeMoved`. The note has not changed, but it was reindexed and its ids are new (a rebuild, or the redundant reindex of architecture §3.2). The refreshed row carries the new ids and the same edit then succeeds.
- **The file is gone:** the `NotFound` error.

The resolved byte range is a claim about the bytes whose hash is `base_hash`. The write path checks both halves: the hash, and then the range.

**A value the declared type does not accept is refused before the write**, as `InvalidValue`: one that does not coerce to the field's kind, or is outside its enumeration (the type-note format of #232). An untyped field accepts any text.

### 2. The write

`Vault::write_field` runs these steps under the per-path lock of ADR-0016 §2:

1. Re-read the file. Refuse with the current hash if it is not `base_hash`.
2. Ask the **planner** for one byte range and its replacement text. The planner parses the bytes just read and refuses with `RangeMoved` unless that parse finds a field with the same key, source and value range as the anchor.
3. Splice with `apply_edits`, the same function editor saves use. Every byte outside the range is copied.
4. Ask the planner to **verify** the result: the target reads back as the value asked for, every other field keeps its key, source and value bytes in the same order, and the number of blocks is unchanged. Refuse otherwise, with nothing written.
5. Keep the pre-write copy (§7).
6. Write the temporary file, re-hash the target, refuse if it moved, and rename. These are ADR-0016 §2 steps 4 and 5, unchanged, with the same stated window.

**The planner lives in serat-parse, behind a trait in serat-core.** Finding the frontmatter, a sibling key or a trailing comment is knowledge of Markdown, which serat-vault must not have (architecture §2.1). serat-parse takes bytes and returns a plan, with no file access. serat-app passes one to the other, so no crate gains an internal dependency.

**Encoding one scalar is not re-serialising.** The planner writes the value's own bytes and nothing else, by these rules:

- **Frontmatter.** The existing quote style is kept if the value can be written in it. Otherwise the value is plain only when YAML reads it back as the same string, and quoted when it does not (`: `, ` #`, a leading indicator such as `[` or `*`, or text that reads as a number, date, boolean or null in a field declared as text). The test is YAML's rules, not only our parser's, because Obsidian reads the same file (C-01). Our parser removes quotes without unescaping, so a value that would need an escape is refused as `InvalidValue`.
- **Inline `key:: value`.** The raw text, trimmed.
- **Lists.** A flow list (`[a, b]`) is replaced as a whole. Every row of a list carries the same range, so any of its ids is a valid anchor.
- **Task marker.** One character, never `]` or a line break.
- **Clear.** A frontmatter value becomes empty and its key stays. Clearing an inline field is refused, because an empty inline field has no row and the next write would create a second field in the frontmatter.

**No value may contain a line break, and no replaced range may span one.** This is what makes undo byte-exact: ADR-0016 writes every inserted separator in the note's majority ending, so restoring a multi-line value in a mixed-ending note would not restore its bytes. The consequence is stated plainly: **a block list, a block scalar and a multi-line scalar are read-only in a view in P2**, refused as `NotEditable`. That narrows FR-VIW-05 and is an open question for the product-analyst (architecture §Open design questions).

**Values that are not what the index says are refused, never half-written.** The parser records only the first line of `note: one` followed by an indented continuation, and records `|` as the value of a block scalar (checked on 2026-12-25). The planner refuses a value that starts with `|`, `>`, `&`, `*`, `!` or `{`, that opens a flow list it does not close, or that is followed by a continuation line.

**Two parser defects must be fixed before any cell write ships.** Both are in shipped code, in `crates/serat-parse/src/frontmatter.rs`.

*A trailing comment is inside the range.* The parser includes a trailing YAML comment in a frontmatter scalar: `status: active # why` is indexed with the value and the range `active # why` (checked on 2026-12-25). A cell write would delete the user's comment, and the property test over byte ranges would pass, because the comment is inside the range. serat-parse must end the value before the comment.

*A space before the colon shifts the range* (found by code-reviewer-234). The value's offset is computed from the trimmed key's length, so `status : active` gives the range ` activ`, one byte early for each space. `RangeMoved` cannot catch this, because the planner uses the same parser and finds the same wrong range. The verify step does: the byte left behind makes the value read back wrong, so nothing is written. Until the parser is fixed, such a cell is refused every time and no refresh helps.

Both fixes change what is derived from unchanged files, so they go under the `INDEX_VERSION` 14 bump that #240 applies.

### 3. Refusal, and the refresh that must follow it (FR-VIW-07)

Refusals are outcomes, not errors: `StaleHash`, `RangeMoved`, `NotEditable`, `InvalidValue`, and `IndexNotReady` while the index is opening or rebuilding. The file is untouched in every one. The cell keeps the text the user typed, and says in place why it was refused. There is no modal and no automatic retry.

**After `StaleHash` or `RangeMoved` the front end re-runs the query, and serat-app submits the path to the index through the ordinary `apply`.** The one exception is an anchor lookup that failed while the index already holds the disk's hash: the index is right, and reindexing would only change the ids again. Without the submit the refresh might not converge: if the watcher missed the change, re-running the query returns the same stale row and every retry is refused. This submit is not a save, so it has its own counter and does not enter the `save_submitted` census. The view refreshes again on the `index://changed` that follows the commit (ADR-0020 decision 3).

**A second edit to a row whose write is not yet indexed is held, not refused.** Its anchor is out of date by our own hand. The front end holds it until the row re-reads with `base_hash` equal to the hash the first write returned, then sends it with the new anchor. If the row returns with any other hash, another program wrote, and the held edit is treated as refused.

### 4. A field the note does not have (FR-VIW-08)

The planner receives the type's declared key order as a list of keys. **That order is the order of the `fields` list in the type note, fixed by #232 and served by the registry (#240).** For an untyped note the list is empty, so the patcher can be built and tested before #240 lands. FR-VIW-08 itself cannot be accepted until it does. The first rule that fits applies:

1. **The key is present with no value** (`status:`, common in Obsidian). The index has no row for it, so the cell looks absent. The value goes after the colon, as ` value`. Appending would create a duplicate key.
2. **The key is present in a form the parser refused.** `NotEditable`. Nothing is appended.
3. **The key is absent and the type declares it.** The new line goes directly after the last line of the nearest earlier declared key that the note has. If there is none, it goes directly before the nearest later declared key.
4. **The note has frontmatter and no declared neighbour applies.** The new line goes after the last key, directly before the closing `---`.
5. **The note has no frontmatter.** A block holding the one key is inserted at the start of the file, after a BOM if there is one. If the file already begins with a `---` line that the parser did not read as frontmatter, the write is refused.

The inserted line copies its neighbour's indentation and uses the note's line ending. Existing keys are never moved, even when the note's order differs from the type's.

### 5. Undo (FR-EDT-08)

A successful write returns `edits` (what was done, in the old text's coordinates) and `inverse` (what undoes it, in the new text's coordinates), both as ADR-0016 patches.

**The note is open in an editor.** Core writes the file; the edit then enters that note's CodeMirror history:

- The front end applies `edits` as **one history-recorded transaction**, isolated from its neighbours (`isolateHistory`), and moves the base to the new hash. It is not recorded as a pending change, so the buffer does not become dirty. This is the one difference from an external change, which ADR-0016 §4 applies outside the history.
- Undo in the editor is then ordinary: it makes a local change, and `save_patch` writes the previous bytes.
- **Unsaved edits** follow ADR-0016 §4 with the same difference: disjoint edits are mapped and stay dirty, overlapping edits take its conflict path.
- **A save in flight** delays the cell write until it resolves. The anchor is then stale and the cell refreshes (§3).
- **A cell write in flight holds an arriving `ExternalChange` for that note**, exactly as a save in flight does (ADR-0016 §2). Without this, a watcher event that overtakes the command's reply would apply the write outside the history, and undo would never reach it. When the reply arrives, the held change's base no longer matches, so it is dropped and `request_external_diff` answers that nothing differs.

**The note is not open.** Nothing opens it. The front end keeps a session list of view writes: path, hash before, hash after, `edits`, `inverse`. Undo sends `inverse` through the existing `save_patch` against the hash after. No new command is needed, and the stale guard applies: if the file has changed since, undo is refused with a notice and nothing is written. The hash that comes back must equal the hash before, which proves that the previous bytes are back. Redo sends `edits` against that hash.

**Undo with the focus in a view** takes the newest entry of that list. If its note is open, the front end asks CodeMirror for the pending undo transaction without dispatching it, and dispatches it only when the buffer is clean and that transaction equals the entry's `inverse`. Otherwise the user has typed since, and the view says to undo in the editor rather than reverting typing the user cannot see. If the note was opened after the write, its editor history does not hold the edit; the undo is written through `save_patch` as for a closed note, and its `inverse` is applied to the buffer as another history-recorded transaction.

The list is per session. After a restart the pre-write copy (§7) is what remains.

### 6. The write echo (FR-VLT-06)

A view write goes through the same sequence as a save: write, `apply` (load, parse, submit), then `record_echo(path, hash)` only after the submit is accepted. There is no second suppressor and no flag for view writes. The two consequences architecture §3.1.1 names are ruled for view writes as follows:

- **Another program writes between our rename and our load.** The index takes their bytes and records their hash. The row then comes back with a hash other than the one the write returned. The view shows their value, and undo of our write is refused as stale. An open buffer still hears of the change, because the editor is told of every watcher event whether or not the index suppressed it.
- **The path never calls `flush()`.** The cell shows the written value when the command returns and its indexed value after `index://changed`.

**The suppressor has a defect that view undo makes ordinary, and it is fixed with this work.** An entry is removed only when its own hash arrives. A write to B and an undo to A inside one 150 ms coalescing window produce one event, carrying A, so the entry for B stays. If another program later restores B, that event matches the leftover entry and is dropped, and the index keeps A. The echo is asked before the row's own hash, so nothing else catches it. **The rule: at most one entry per path. Recording replaces the path's entry, and an event for the path removes it whether or not it matches.** An entry then means "the last thing the save path gave the index for this path", which is the only case where suppressing is right. The cost is at most one redundant reindex.

What the view-write test asserts, with the watcher event delivered by hand so that no timing is involved:

- after a write, exactly one committed batch for the path, the echo consumed, and none pending;
- no `ExternalChange` for a note open at the written hash, and no change to the document when one arrives while the write is in flight;
- a refused write changes no byte and records no echo beyond the one its resubmit earns;
- write B, undo to A, one event, then an external restore of B: the index holds B;
- the event handled before the submit: the note is indexed twice and the rows are the same. **This is allowed by late recording (architecture §3.2)**, so "exactly one" in FR-VLT-06 holds when the submit is recorded before the watcher's event is handled, not in every interleaving.

### 7. RISK-001: a pre-write copy replaces the git auto-commit

The register asks for a git auto-commit before any view-originated write in first releases.

| Option | Ruling |
|---|---|
| Git auto-commit | **Withdrawn.** It protects only vaults that are repositories. It would commit whatever else the user has changed or staged, and run their hooks. It also contradicts architecture §3.4: whether a vault is a git repository is the user's business. |
| The atomic write and TC-030 alone | **Not enough for first releases.** The atomic write protects against a crash, and TC-030 proves that no byte outside the range changes. Neither catches a range that is itself wrong. The trailing-comment defect in §2 is exactly that case, and it was found in shipped code. |
| The recovery journal | **Not a substitute.** It holds unsaved editor buffers, and is cleared on clean shutdown. |
| A pre-write copy | **Adopted.** It works in every vault, touches one file, and is taken from the bytes the hash check has just accepted. |

Against the hostile cases, the copy is equal to a git commit or better:

| Case | Git auto-commit | Pre-write copy |
|---|---|---|
| TC-032, concurrent external edit | The commit may hold bytes other than those the write was checked against. | Holds exactly the bytes the hash check accepted, under the path lock. |
| TC-033, undo and redo | Holds the previous bytes, at the cost of a commit in the user's history. | Holds the previous bytes, with no trace in the user's history. |
| TC-034, crash mid-write | A crash during the commit can leave git's own lock file for the user to clear. | A crash leaves the note intact, with at most one spare copy or temporary file. |

**Neither covers one case:** an external write that lands between the re-hash and the rename is lost under both, because both are taken before it. That is the window ADR-0016 §2 states.

**The rule.** Before `write_field` writes the temporary file, it writes the note's current bytes, unchanged, to `.serat/prewrite/<the note's folder>/<UTC time>-<note name, shortened>-<first 16 hex digits of base_hash>.md`, through the same temporary-file, fsync and rename path and with the note's permissions. The vault's folders are mirrored under `prewrite/`, so the copy's place says which note it came from when two notes share a name. Pruning removes folders it empties.

- **If the copy cannot be made, the write is refused** with `Io`. Goal 1 outranks the edit. A `.serat/` that is read-only, or is a symbolic link, therefore blocks **every** cell edit in the vault until it is repaired; editor saves are unaffected. The error's `path` is the copy's path, not the note's, and its message says that the safety copy could not be written and the note was not changed, so it does not read as a fault in the note.
- **Retention:** 30 days or 64 MiB in total, whichever is reached first, oldest removed first, never the copy just made. Pruning runs after a vault opens and after a write. Both numbers are choices, not measurements.
- **Nothing reads the copies** except the user, by hand. Deleting `.serat/` loses the safety net and nothing else, so C-02 holds. A rebuild does not touch them.
- **Undo and redo are not copied.** Both go through `save_patch`. Undo returns to bytes that were copied when the write was made, and redo starts from those same bytes. Editor saves are not copied either: the user has that file open. The fsync count that ADR-0019 pins for a save is therefore unchanged.
- **Privacy:** a copy can outlive the note it came from, and leaves the machine if `.serat/` is synced or committed. The threat model records this.

**When it may be removed.** Only by a further amendment, once the P2 gate has passed with TC-030 and TC-032 to TC-034 green and the owner's use of writable tables has produced no wrong-range write.

### Consequences of the amendment

**Positive.** A cell edit, its undo and an editor save share one splice function, one lock, one stale guard and one echo rule. A planner bug is stopped by the verify step, or leaves a copy.

**Negative.** A cell write parses the note twice before writing and once more to index it, and adds a file copy with its fsync. On a 5,000-line note a parse is about 31 ms (ADR-0020), so three are about 93 ms. This runs off the webview's thread and no keystroke waits for it. No budget covers it. The implementation adds a report-only benchmark (working agreement 4). Block lists stay read-only.

**Risks.** The verify step uses the same parser as the plan, so a parser that misreads YAML consistently passes it. The guard against that is TC-030's corpus, which must include trailing comments, spaces before the colon, empty keys, continuation lines, quoted values, CRLF, mixed endings and BOMs.

### Open questions

All three go to the product-analyst with #236, and are listed in architecture §Open design questions:

- May block lists, block scalars and multi-line scalars stay read-only in a view in P2 (FR-VIW-05)?
- Does FR-VLT-06's "exactly one incremental reindex" need rewording (§6)?
- How do a view write and its undo reach a note open in two panes (FR-EDT-09)?

### Implementation tasks

To be opened when this merges. Work that changes the editor or the write path has been allowed by the owner since 2026-12-31, except cell editing, which waits for the owner's week in the vault (P2 plan §8, D1; decision 15 in `status-p2-structure.md`).

- **`[P2/impl] Correct frontmatter value ranges: end before a trailing comment, and allow for spaces before the colon`**: rust-core-dev, serat-parse. Serves FR-STR-03, FR-VIW-06, NFR-MNT-03. Lands with `INDEX_VERSION` 14 (#240).
- **`[P2/impl] Keep one echo entry per path`**: rust-core-dev, serat-vault. Serves FR-VLT-06, FR-VLT-04.
- **`[P2/impl] Field planner, write_field, anchor resolution and the pre-write copy`**: rust-core-dev, serat-core, serat-parse, serat-vault, serat-index. Serves FR-VIW-06, FR-VIW-07, FR-VIW-08, NFR-MNT-03 (TC-030).
- **`[P2/impl] write_field command, base advance and refusal resubmit`**: tauri-app-dev, serat-app and `contracts/ipc.rs`. Serves FR-VIW-05, FR-VIW-07, FR-VLT-06.
- **`[P2/impl] Cell editing, held edits and unified undo`**: vue-frontend-dev. Serves FR-VIW-05, FR-EDT-08.

### Objections recorded for the amendment

**rust-core-dev, vue-frontend-dev, tauri-app-dev and test-engineer were not consulted in the session that wrote this**; the architect had no channel to them. Their objections are **absent, not waived**. Where I expect them:

- *rust-core-dev:* two parses per write, and whether verification can stop at the frontmatter.
- *vue-frontend-dev:* comparing CodeMirror's pending undo transaction with `inverse`, and one note in two panes (FR-EDT-09), which this contract does not cover.
- *tauri-app-dev:* refusals as outcomes where `save_patch` reports `StaleHash` as an error.
- *test-engineer:* FR-VLT-06's "exactly one", given §6's last assertion.

### Tested against

1. **The shipped parser**, run on 2026-12-25 over nine short frontmatter samples. It found the trailing-comment defect and the continuation-line case, and confirmed that an empty key produces no row and that BOM and CRLF frontmatter is read.
2. **The key-offset arithmetic** in the same file, read by code-reviewer-234 and checked again by hand: `status : active` yields ` activ`.
3. **The shipped suppressor and reconciler**, read rather than run: the leftover-entry sequence in §6 follows from `EchoSuppressor::take_echo` and the order of checks in `Reconciler::submit`. The test in §6 is what would demonstrate it.
4. **Not yet tested:** a real vault. TC-030's corpus is the case that would, and test-engineer owns it.

## Amendment 1, narrowed for views (2026-12-25, task #245)

**Status:** ruled by the architect on PRD v1.16 (task #236) · **Serves:** FR-VIW-05, FR-VIW-08, FR-EDT-08, US-14 · **Honours:** C-01, C-04, ADR-0021 Amendment 1

The PRD allows less than Amendment 1 designed. **Where the two differ, this section applies in P2.** The text above is kept because the wider mechanism is sound and may be opened later.

| Amendment 1 | In P2 |
|---|---|
| §2: a flow list is replaced as a whole | **A list cell is read-only**, flow or block, declared or not. |
| §2: silent on a key that occurs more than once | **A repeated key is read-only.** It counts the note's own occurrences, in frontmatter and body together. Fields on task lines are not counted (ADR-0021 Amendment 1 §1). |
| §4: any missing key may be created | **Only a field that the note's active type declares, and that is a scalar, is created.** This includes rule 1, a key present with no value: the cell looks absent, so filling it is creation. An untyped note gets no new field from a view. |

- **The core enforces this, not only the view.** Each case is refused as `NotEditable`, and no byte changes. serat-app refuses an undeclared key from the registry before it calls the vault. The planner refuses lists and repeated keys from the bytes it has just parsed, because the row's count can be stale.
- **The command does not carry a list value in P2.** Adding the variant later is additive.
- **The write-back task owes these tests**, each asserting `NotEditable` and an unchanged file: `a_list_cell_is_not_editable` (flow and block), `a_repeated_key_is_not_editable` (twice in the body, and once in each of frontmatter and body), and `an_undeclared_key_is_not_created` (absent, present with no value, and an untyped note). A fourth, `a_key_repeated_only_on_a_task_line_stays_editable`, guards the count.
- §4 rules 3 to 5 stand for declared fields. The empty key order for untyped notes remains only as a way to test the planner.
- **A single inline field stays editable**, in either form. If its value is quoted (ADR-0021 Amendment 1 §2), the write keeps the quotes, as in frontmatter. In the bracketed form the new value must keep its brackets balanced. In both forms a value that would read back differently, for example because it contains a bracketed field, is `InvalidValue`.
- A task row's `due`, `owner` and `est` have no anchor and are read-only.

**The parser fixes of §2 cover more than ordinary scalars.** Ending a value before a trailing comment, and allowing for spaces before the colon, must also apply to `type`, `title` and flow lists. These may be read on other paths than a plain field. The cases are in ADR-0021 Amendment 1; both fixes land with #240.

### Open questions after this section

- **Closed:** block lists, block scalars and multi-line scalars stay read-only in P2 (FR-VIW-05).
- **Closed:** FR-VLT-06 now allows one redundant reindex when the watcher's event is handled before the echo is recorded.
- **Closed for P2 by Amendment 2:** §5 designs no undo shared by two panes. With one pane, §5 is enough. The two-pane clause of FR-EDT-08 waits for FR-EDT-09.

vue-frontend-dev and rust-core-dev have not yet read this section.

## Amendment 2 (2026-12-31, task #365): view undo with one pane, and a cell edit held at close

**Status:** ruled by the architect; the implementing roles have not read it (*Objections*, below) · **Serves:** FR-EDT-08, FR-EDT-09, FR-VIW-05, NFR-REL-01, US-14 · **Honours:** C-02, C-04, ADR-0012, ADR-0016, ADR-0018

**Context.** The application shows one editor pane. FR-EDT-09 (panes) is a Should in P2 and may slip, by the owner's decision of 2026-12-31. FR-EDT-08 is a Must, and one of its clauses needs two panes. Until now the whole cell-editing task waited for that clause.

### 1. One pane now, panes later

1. **With one pane, §5 is the design, and the cell-editing task no longer waits for the architect.** It covers every clause of FR-EDT-08 except the two-pane one.
2. **The two-pane criterion binds when panes ship.** PRD v1.24 keeps it in FR-EDT-08, unchanged and at Must, binding from the moment FR-EDT-09's panes ship, in whatever phase; panes are not delivered until it passes. Before that there is nothing to show or test it with. **Whether P2 may close without it is the owner's to confirm, and is not confirmed yet** (PRD, open questions; TC-033 in the P2 gate protocol). Building cell editing does not wait for that answer.
3. **One buffer per note, not per pane.** The base text and hash, the pending changes, the undo history and the save in flight belong to one object per open note, and a pane shows that object. P2 builds it so with one pane. This is what will make a write one step that is never applied twice.
4. **The contract stays as it is when panes come.** `write_field` returns `edits`, `inverse` and hashes that name a note and no pane. `note_opened` is sent when the first pane shows a note and `note_closed` when the last one stops, so serat-app keeps one base per path, as now. An external change is applied once, to the one buffer.

How two CodeMirror views share a document and its history is left to FR-EDT-09's own design. A history per pane, with writes forwarded between them, is rejected: undo in both would apply the inverse twice.

### 2. View undo, completed

`table-cell-edit.md` proposes that undo on a focused cell undoes the newest view write of the session, wherever it was made. **That is what §5 rules, and the spec's table of refusals is adopted**: what stays in the list, what is dropped, and that one press never falls through to an older write. These rules decide which case applies:

| The note now | Undo |
|---|---|
| Not open; the file is at the hash after | `save_patch` with `inverse` and `local_only` |
| Not open; any other hash | Already undone if it is the hash before, otherwise stale. Dropped |
| Open, and this buffer took the write; clean, at the hash after, and its pending undo equals `inverse` | Dispatch that undo, and save at once |
| Open, and this buffer took the write; clean, at the hash before | Already undone in the editor. Dropped |
| Open, and this buffer took the write; anything else | "Typed since": refused, and stays. If an external change was applied to the buffer since, it is stale and dropped |
| Open, but opened after the write | As for a note that is not open, if the buffer is clean; then `inverse` is applied to the buffer as a recorded step (§5). A buffer with unsaved text is "typed since" |

- **So each entry records which buffer took the write, if any.** Closing a note ends its history; opening it again makes a new buffer.
- **An undo from a view saves at once,** without the idle timer: the user is looking at the table, and FR-EDT-08 is about the file.
- **The list belongs to the open vault** and is emptied when another opens. A new view write empties the redo list.

### 3. A cell edit still held when the application closes

A second edit to a row waits until the index has re-read the first (§3). If the window closes in that time, the edit has been committed by the user and written nowhere.

| Option | Ruling |
|---|---|
| Drop it | **Rejected.** It is lost silently. |
| Ask before closing | **Rejected.** The close would wait for an answer, and an operating system that is shutting down does not. |
| Write it by key alone, without the index | **Rejected for now.** The file at the first write's hash does say where the one occurrence of a key is, so it could be made sound. It would be a second way to choose the bytes, in the mechanism with the highest risk, for a rare case. |
| Try within the existing bound, and record what is left | **Adopted.** |

- **The bound does not change.** It is the 2 s of `app://closing` (architecture.md §3.1.1 item 6), shared with the editor's flush. The index is still running during that wait, and a write is normally indexed well inside it.
- **Unsaved text goes first.** The editor's flush never waits for a cell edit. If saving that text makes a held edit stale, the edit is recorded and not written.
- **Then the held edits**: the front end waits for `index://changed`, reads the row again, and sends the edit by the ordinary rule of §3. It starts no write after 1.5 s.
- **serat-app knows the held edits before any close begins.** The front end sends the whole list with `report_held_edits` each time it changes, one call at a time, and the last one received stands. A held edit stays in the list until its own write has been answered. The call ends no wait. **`flush_ack` carries no edits**, so an acknowledgement that comes late or never, because a save hangs on a slow drive, loses none.
- **From `app://closing` on, cells take no new edit**, as the editor takes no typing.
- **What is recorded** is the last list, without the edits whose write has succeeded, plus every cell write that was refused or failed during the wait, whose refusal nobody saw. An edit refused earlier was shown to the user and is not in it. A write still running when the wait ends is recorded with `maybe_written: true`, because its outcome is not known. **An edit is the same one if its `edit_id` is equal, and never because its content is** (below). A doubt is settled towards recording: a notice about an edit that was written costs a look, a missing one costs the value.
- **Each committed edit has an `edit_id`,** a random UUID the front end makes when the user commits it. `write_field` and `report_held_edits` both carry it. Sending the same edit again, after the index has read the row, keeps the id; a new commit gets a new one, also when note, field and value are the same. Comparing content was wrong: a cell set to true (written), to false (written) and to true again (held) would match its own first write, and the held edit would be dropped with no notice while the note keeps false. Comparing with the latest successful write alone would repair that case, but not the one where another program set the note back in between.
  - serat-app keeps the ids whose write succeeded until the vault closes, because a report sent before the answer can arrive after it. The id is compared and nothing else: it is not in the record. One longer than 64 bytes is not kept and matches nothing, so its edit is recorded.
- **serat-app writes the record outside the vault**, in a new file of its own (*Where the list is kept*, below), **when the wait ends and before it asks for the open-vault lock.** A hung save holds that lock, and closing the vault waits for it.
- **At the next open of that vault** a notice, not a modal, names the note, the field and the value, and offers to open the note. **Nothing is written by itself:** the note may have changed.
- **If the file cannot be written** (no such folder, no permission, a full disk), the close goes on and is not delayed. The reason goes to stderr, without the values. serat-app keeps the list in memory, so after a vault switch the notice still comes when that vault is opened again in the same run. If the application is exiting, the edit is lost.
- **`app://closing` is sent more often.** When this was written it needed a note open in the editor, and a `write_field` accepted since the vault opened was to be a second reason, because the table's note may have been closed since. Since task #391 it is sent whenever a vault is open, which includes that case (architecture.md §3.1.1 item 6).

#### Where the list is kept

**The folder is `Serat Unwritten Edits`, spelled so on every platform, directly in `dirs::data_local_dir()`:** `~/Library/Application Support` on macOS, `%LOCALAPPDATA%` on Windows, `$XDG_DATA_HOME` or `~/.local/share` on Linux. It is not inside the settings folder `Serat`. On macOS `dirs` 6.0.0 gives the same parent for settings and data, and a file system that ignores case makes `serat` and `Serat` one folder, so a name that differs only in case is not enough.

- **One new file per close, never an update.** The name is the first 16 hex digits of the BLAKE3 of the vault's canonical root, then the UTC time to the millisecond, then `.json`. So a close reads nothing first, **an older file is never overwritten, cut or replaced, readable or not,** and no older edit makes room for a newer one.
- **The file is created under its final name with `create_new`**, which fails if the name is taken, on every platform and file system. No rename is used, because on Unix a rename replaces its target. If the name is taken, `-2`, `-3` and so on are tried before `.json`, up to 99; after that the file counts as one that cannot be written. This happens when one close writes two lists for one vault, the new one and one still in memory, or when two processes close at once.
- **It is written, then synced.** If that fails, the part written is deleted and the list stays in memory. If the process is killed in between, a partial file is left and is reported as unreadable. A temporary file would hide that loss instead.
- **The file is indented JSON that a person can read:** the vault's folder, the time, and for each edit the note, the field and the value.
- **Only the user's account may read it.** On Unix the folder is created with mode 0700, and set to it if it exists with a wider one. The file is created with mode 0600, not narrowed afterwards. If either call fails, the file counts as one that cannot be written. **On Windows Serat sets no access rule.** The file inherits those of `%LOCALAPPDATA%`, which by default admit the user, SYSTEM and Administrators. Serat does not check them, and this was not tested.
- **A record holds whole edits up to 256 KiB, and never cuts a value.** serat-app applies the bound itself, whatever it is sent, counting for each edit the UTF-8 bytes of its `edit_id`, note, field and value, plus 64, so that an edit with an empty or cleared value is not free. **It applies it when a report arrives,** so that no more than that is held in memory, and again when the record is written, because writes refused during the wait are added then. Each time it goes through the list in order and counts each edit that does not fit; the file records the number and the notice says it.
- **Nothing in the record is trusted as a path.** The note's path is text that serat-app stores and never opens; `Open note` goes through the ordinary `read_file` and its checks (T-07). The vault's folder and the file's name come from serat-app's own state, never from the front end (NFR-SEC-06).

**Why not in `.serat/`.** The file holds the only copy of a value the user typed. C-02 lets nothing depend on state that lives only in `.serat/`, which the user may delete at any time. Outside the vault it also stays out of the vault's git and sync. **Why not beside the settings.** That folder is meant to be put under version control (FR-PLT-05), and on Windows it roams between machines.

**ADR-0024 rejected a per-user folder for the extraction cache,** because nobody would look there and moving a vault would lose it. That was right for a cache: it can be made again, so keeping document text out of sight bought nothing. Here the text cannot be made again, so `.serat/` is ruled out, and the two objections are answered instead: Serat tells the user where the file is, and it speaks up when the vault is gone.

#### What the user sees

- **This vault's files:** the notice names each edit, and the file's place. `Dismiss` deletes exactly the files it showed.
- **A file that cannot be read** is left as it is. It is reported once per run, at launch and in whatever vault opens first, until `Not now` or `Remove`. Its vault's folder and its counts are null, because only the file could tell them. Only the user's `Remove` deletes it.
- **A file whose vault is not at its old folder** (moved, renamed, deleted, or on a drive that is not connected) is reported in one line at launch, in whatever vault opens: the old folder, the number of edits, the file's place, `Remove` and `Not now`. The values are not shown there, because the webview showing one vault is not given another's text; the user opens the file to read them.
- **`Not now` is remembered beside the file it is about.** serat-app creates an empty file with the same name plus `.later`, mode 0600 on Unix. It stops the launch line for that file, at this and later launches, and nothing else. It is deleted after its file is, and one left without its file is ignored and may be deleted, because it holds nothing. So the webview keeps no state, and the settings, which may be under version control, name no vault. If it cannot be created, `Not now` holds for this run only.
- **A list that could not be saved to a file** is an entry with no place, for as long as the application runs. For the open vault the notice shows its values and says that they are in no file. In another vault it is reported at once, like a missing vault: the folder, the number, and that opening that vault before quitting is the way to see them. serat-app tries to write it again at each later close, the exit included. `Dismiss` drops it from memory. It cannot be put off.
- **A command, `Show unwritten table edits`,** lists every file in the folder at any time, on the same terms.
- **Serat never deletes one of these files by itself,** whatever its age. The user documentation names the folder on each platform.

#### What is still lost

- **A held edit when the process is killed or crashes.** serat-app's list is in memory. **There is no limit on how long an edit can be held:** it waits for the index to read the row again, and the index can be busy. Writing the list to disk at each change would close most of this, and would put typed text outside the vault in ordinary use. That is not done unless the owner's answer on NFR-REL-01 asks for it (PRD v1.25, open questions). Until then the requirement is not met for such an edit, as it is not for unsaved text in the editor.
- **A held edit the front end could not report**, because it froze in the moment between the commit and the call.
- **An edit left at exit when the file cannot be written**, also at the last try. Only stderr says so.
- **A list held only in memory**, after a vault switch, if the process is killed or crashes before a later close has saved it.
- **An edit past the 256 KiB.** The notice gives the number, not the values.

**Known limit: a vault is known by its folder.** If the vault was moved and something else now stands at the old place, its file is not reported as a missing vault's. A different vault opened at that place is shown the edits. A copy of a vault at another place is not shown them. The command lists the file in every case.

### Tests owed by the cell-editing task

- **Undo**, each asserting the bytes on disk: every row of the table in §2; two writes to one note undone in turn; an online-only note refused and not downloaded; the list empty after a vault switch.
- **A save that hangs past the bound:** the editor's flush never returns and no acknowledgement comes; the held edits are in the file, and the file is there before the vault has closed. The same on a vault switch.
- **The list in serat-app:** the last report stands; one for another vault is ignored; an edit whose write succeeded is not recorded, also when the report naming it arrives after the write's answer; **a cell set to true (written), false (written) and true again (held) at close: the held true is recorded**; the same when another program set the note back after the first write; one running at the deadline is recorded once, as `maybe_written`; a longer list is cut to 256 KiB when it arrives, also one of very many cleared cells, and the bound holds again with refused writes added; a note path that leaves the vault is stored as text and nothing is opened.
- **Close:** a held edit is written when the index answers in time; it is recorded when the index does not, and the close still ends within the bound; unsaved text is saved first; an edit refused during the close is recorded; the event is sent with no note open after a cell write; the notice at the next open, and its dismissal; two closes in a row keep both lists; nothing is written under the vault; a file that cannot be written does not delay the close, and its values are not in the log.
- **The folder:** on each platform it differs from the settings folder when compared without case, and neither is inside the other. On Unix the folder is 0700, also when it existed with a wider mode, and the file is 0600 from its creation.
- **Names:** two lists of one vault in one close, at the same millisecond, give two files and both are whole; an existing file of the wanted name is unchanged, byte for byte; a full disk leaves no partial file and the list in memory.
- **The files:** an unreadable file is unchanged after a close and after a dismissal, and is reported; a dismissal deletes only the files it showed; a file whose vault is gone is reported without its values and is still there after `Not now`; edits past the bound are counted; a name that is not in the folder's own listing is refused.
- **`Not now` and memory:** `Not now` survives a restart, leaves the file as it is and does not hide a newer file; its marker goes with its file; a list that could not be saved is marked so, is reported after a vault switch, and is written at the next close if that is possible by then.

### Consequences

**Positive.** Cell editing can start without panes, and panes need no change to a command. **Negative.** While panes have not shipped, one criterion of FR-EDT-08, a Must, is untested, and the P2 gate record says so. A folder outside the vault, four small commands and a notice exist for a rare case. Files that the user never removes stay for good. **Risk.** A buffer tied to the pane component would work today and break §1 rule 3 unseen, so the review of the cell-editing change checks for it.

### Objections recorded

**vue-frontend-dev and tauri-app-dev were not consulted**; the architect had no channel to them in this session. The likeliest objection is to §3: that a notice without a stored value would be enough. The value is kept because the user cannot be expected to remember it at the next launch.
