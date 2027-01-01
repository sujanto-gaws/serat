# ADR-0016: Editor saves are patches against a base, and external changes arrive in the same coordinates

**Status:** accepted — code-reviewer approved task #5 (merged at `d0d5300`); these nits folded in afterwards; §2 step 3, §3 and §4 amended from task #33's implementation on 2026-10-20 and after code-reviewer-2's review; §2's save triggers amended on 2026-12-31 (task #374, *The 2 s bound*); §4 amended on 2026-12-31 (task #390, a vault switch), and §3 (task #391, a refused registration; amended on 2027-01-01, task #444) · **Date:** 2026-09-24 · **Serves:** FR-VLT-03, FR-VLT-05, NFR-REL-01, NFR-CMP-01, C-04, US-06, US-07
**Extended by ADR-0008 Amendment 1 (P2, task #234):** a view's field write enters an open buffer as a history-recorded change, and holds an arriving `ExternalChange` as a save in flight does (§2, §4)
**Honours:** ADR-0006 (the document stays text), ADR-0008 (no serialiser in any write path — extended here from view writes to editor saves), ADR-0007 (the wire types are generated)

## Context

P0's `write_file` takes the whole document. That was acceptable for a text box, and `contracts/ipc.rs` already refuses the one way it could corrupt a file — a lossy UTF-8 read followed by a save. **P1 puts CodeMirror 6 behind it, and CodeMirror has a second way.** With no `lineSeparator` configured, CM6 splits lines on `\r\n`, `\n` and `\r` and joins them with `\n`. Saving `doc.toString()` therefore rewrites every line ending of a CRLF note (the 20k benchmark vault's manifest counts `notes_crlf: 399` and `notes_bom: 79`) and of any note with mixed endings, although the user changed one word. That is a re-serialisation, which C-04 forbids. It would pass every test that uses LF fixtures, and every Obsidian user on Windows would see it first as a whole-file git diff.

Setting `lineSeparator` to the file's dominant ending fixes pure-CRLF notes and still rewrites the minority endings of a mixed one. **The defect is not the separator. It is that a save sends a document instead of the edit.**

FR-VLT-05 needs the reverse direction in the same terms. An external change has to reach the buffer as a minimal edit: cursor at line 40 stays when line 5 changes, and undo still reaches earlier states (§3.3). It must also meet the case §3.3 does not cover — local edits that have not been saved yet — without discarding either side (NFR-REL-01).

It is an ADR because the IPC contract, the front end's buffer model and serat-vault's write path are all built on it.

## Options considered

1. **Whole-document save with `lineSeparator` detected per file.** Fixes pure CRLF, breaks mixed endings, and leaves "no byte outside the edit changes" as a property nobody can assert. Rejected.
2. **Whole-document save, with Rust re-inserting the original line endings by aligning lines.** A heuristic that reconstructs what the edit was from its result — a serialiser by another name. Rejected, on ADR-0008's own reasoning.
3. **Byte offsets from the front end.** The front end holds UTF-16 text and does not know the file's bytes (endings, BOM), so it would have to reproduce the file's encoding exactly to compute them. Rejected.
4. **Patches in line/column coordinates of the base, applied by Rust to the base bytes.** Chosen.
5. **For reconciliation: diff in the front end.** Rejected: the diff of a large note belongs off the webview's main thread (goal 2), and Rust already has both the base bytes and the disk bytes.

## Decision

### 1. One coordinate system, both directions

A position is `{ line, col }`: `line` is 0-based; `col` is in **UTF-16 code units** within that line, which is CodeMirror's native unit. Lines are split on `\r\n`, `\n` and a lone `\r`, exactly as CM6 splits them. The line terminator is not part of any line, so no position can fall inside a `\r\n`. **Every line separator — `\r\n`, `\n` or a lone `\r` — occupies exactly one offset in CM6's `Text` model** (`@codemirror/state`'s public `Text.length` and `Text.line(n).from` count it once), which is what makes `{line, col}` independent of separator width. **This holds only while no `EditorState.lineSeparator` facet is configured.** With the facet set, CM6 splits on that one string alone, and a lone `\r` or a `\n` in a CRLF note becomes line content rather than a separator. The front end's patch builder (`patches.ts` in the editor module, on `task/p1-21-editor`) relies on the facet being absent, so configuring it anywhere is a change to this ADR. Assuming a CRLF costs two offsets puts every column off by one on a mixed-ending file; the first tests written against this rule did exactly that (vue-frontend-dev, task #21). A BOM is part of line 0's text, as it is in CM's document. **That holds only if the front end builds the document from `read_file`'s `String`, which keeps U+FEFF, and never runs the bytes through a default `TextDecoder`, which strips it.** If the BOM were stripped, every column on line 0 would be off by one. The shared table test therefore includes a BOM case. A file that is not valid UTF-8 is never opened for editing (`IpcError::NotUtf8`, already in the contract), so every column maps to exactly one byte offset.

The mapping from `{line, col}` to a byte offset in the base bytes is **one pure function in serat-vault**, beside `write_atomic`, and both directions use it.

### 2. Saves are patch sets

The front end keeps, per open note, the **base** — the `Text` as last loaded or saved, and its hash — and the **ChangeSet composed from every document change since the base**. A save sends `[{ from, to, insert }]` in base coordinates, with `base_hash`. serat-vault then:

1. re-reads the file and refuses with `StaleHash` if its hash is not `base_hash` — the optimistic lock of §6.1;
2. maps each range onto byte offsets and checks the ranges are ordered and disjoint;
3. converts every separator in `insert` to the note's line ending, writes `\r\n` instead where that ending would fuse with a neighbouring `\r`, and refuses a deletion that would fuse two endings (the rules are below);
4. splices and writes the temporary file, then **re-hashes the target immediately before the rename** and refuses with `StaleHash` (removing the temporary file) if it moved;
5. renames (FR-VLT-03) and returns the new hash.

**The note's line ending is its most common terminator in the base bytes of this save, with ties going to whichever kind appears first. A lone `\r` is the ending only when it is the note's only kind. A note with no separator at all uses `\n`.** Every separator in `insert` (`\n`, `\r\n` or a lone `\r`) becomes that ending. The rule is stateless: it is read from the base at every save, and nothing about it is remembered in memory or in `.serat/`, which goal 1 and C-02 rule out for something written into the file. Two consequences are accepted.

- **A stray `\r` does not set the ending.** Under an earlier draft's "first terminator" rule, one lone `\r` near the top of an LF note made every new line a lone `\r`, which `git diff`, `grep`, `wc` and most editors misread. Majority makes the stray the exception it already is (code-reviewer-2's review of this amendment, ruled by lead).
- **After a save removes the last separator of a CRLF note, later inserts use `\n`.** The file then has no ending left to preserve, and a one-line file carries no ending for a user to lose. If the user wants CRLF back, their tool's normalisation restores it, and Serat preserves it from then on.

**Two endings can fuse in a mixed-ending note, and the two ways it can happen are handled differently.** A lone `\r` followed directly by a `\n` reads as one `\r\n`, which swallows a line.

- **The insert form is avoided by choosing what Serat writes.** With `\n` as the ending, an inserted separator that would land directly after a lone `\r` in the base (an insert at the start of the line that a lone `\r` ends, beginning with a separator) is written as `\r\n` instead. In base `a\rb\nc\n` the ending is `\n`, and pressing Enter at the start of `b`'s line (inserting `\n` at line 1, column 0) writes `a\r\r\nb\nc\n`, not `a\r\nb\nc\n`. `\r\n` cannot fuse with a neighbour on either side, because CM6 reads `\r\r\n` as `\r` then `\r\n`, and `\r\n\n` as `\r\n` then `\n`. The separator bytes in an insert are Serat's own, so this is choosing what is written into the user's range, not re-encoding anything outside it, and ADR-0008 holds. Under the majority rule this is the only insert that can fuse: `\r\n` as the ending never fuses, and `\r` is the ending only when the note contains no `\n`.
- **The deletion form is refused.** In base `a\rx\nc`, deleting `x` would leave `a\r\nc`, where the lone `\r` and the `\n` fuse. Fixing that would mean changing a byte outside the user's range, which ADR-0008 forbids. So serat-vault refuses with `VaultError::LineEndingsWouldFuse`, which reaches the front end as **`IpcError::LineEndingsWouldFuse { path, line }`**. That is a distinct variant (`contracts/ipc.rs`), because `InvalidPatch` means a client bug that is only logged. This refusal is a legitimate edit that has to be explained to the user. The file is not touched. **The front end shows a clear error naming the line**: the save was refused because the note mixes line-ending styles there. The buffer stays dirty and intact, and the user can edit that line differently or normalise the note's endings in another tool. The save is never retried automatically, because it would be refused again.
- **Both are backstopped by a line-count check.** The patched text must have exactly as many lines as the base, plus the lines the edits add, minus the lines they remove, or the save is refused. The check is sound, as code-reviewer-2 argued. No position falls inside a `\r\n`, so a splice can never split a separator. Every separator an insert brings is counted. So the only way the count can differ is two separators becoming one, and a fuse can only lower the count. **This can only happen in a mixed-ending note.** With one kind of ending, every inserted separator is that kind, so a `\r` and a `\n` from different separators never meet.

**The remaining window is stated as a bound rather than hidden.** An external write between step 4's re-hash and the rename is overwritten. The window is one hash of the current file plus one `rename` system call. For a note of the benchmark vault's 2 KiB mean that is well under a millisecond, and it is proportional to file size. Closing it entirely needs a lock no other editor honours. **The loss in that window is silent.** The other writer's bytes are gone from disk, and nothing reports it: the watcher sees only our rename, which carries our own hash. What bounds the loss is the size of the window, not any detection. The upgrade path, if #23 shows the window matters, is an atomic exchange that fails when the target has moved: `renameat2(RENAME_EXCHANGE)` on Linux, `renamex_np(RENAME_SWAP)` on macOS and `ReplaceFileW` on Windows. Each can detect the change after swapping and restore the other writer's bytes. #23's hostile test writes externally between the step-1 check and the rename, and asserts the step-4 refusal.

**That window covers external writers only. Two of Serat's own writers are serialised by a lock** (code-reviewer-3, on #33). Without one, two in-process writes to the same path can both pass step 4's re-hash before either renames:
- `save_patch` against `write_file` with a `base_hash`;
- `save_patch` against a view's write-back (§6.1).

Each renames over the other, and **one returns `Ok` with its bytes already lost**. That is worse than the external case: both writers are Serat, so a lock is available, and leaving the race open would be a choice rather than a bound. **The rule: `Vault` holds an in-process mutex per path, from step 1's re-read to the rename, in both `write_patch` and `write_atomic`.**
- Every content write in the process goes through one of those two functions, so the lock covers every in-process writer.
- The lock is keyed by `VaultPath` and held only for the duration of one write. Entries are removed when no writer holds them, so the map stays bounded by concurrent writes, not by vault size.
- No other lock is taken while it is held, and nothing blocks on the index or the front end inside it.
- **The second writer then sees the first writer's hash at step 1, and is refused with `StaleHash`**, which is the designed path (§4), instead of a silent loss.
- Task #48 implements it. Its hostile test runs the two writers concurrently against one path, many times, and asserts that exactly one returns `Ok` and the other `StaleHash`, and that the file holds the bytes of the one that returned `Ok`.

**Ordering between saves and external changes.** Tauri orders neither command responses against events nor events against responses. So the front end applies these rules, and nothing else:

- An `ExternalChange` is applied **only when its `base_hash` equals the buffer's current base hash**.
- **While a save is in flight, an arriving `ExternalChange` is held**, not applied. When the save resolves, the held change is applied if its `base_hash` now equals the base; otherwise it is dropped **and `request_external_diff` is called**.
- **Any other mismatch drops the change and requests a fresh diff** against the current base (`request_external_diff(path, base_hash)`). serat-app answers with an `ExternalChange` computed from the disk bytes of that moment, or with nothing when disk equals the base.
- **A save refused with `StaleHash` leaves the buffer dirty and is never retried blindly.** The front end **always calls `request_external_diff`** — it does not wait for an event that may already have been dropped — and the outcomes of §4 decide what happens next.
- **At most one save per note is in flight.** A save triggered during another save does not start; triggers coalesce into one save issued when the in-flight save resolves, carrying every change made meanwhile against the base that save produced.
- **When serat-app no longer holds the bytes for the requested `base_hash`** (the note was closed and reopened, or a newer base replaced it), `request_external_diff` returns an **`IpcError::StaleHash` carrying the current disk hash**, never a guess. The front end treats it as an overlapping change, which is the conflict path of §4, so the user chooses and nothing is merged on stale coordinates.

#23 tests both arrival orders (response before event, and event before response) and the external write between check and rename.

**Bytes outside the patched ranges are copied, never re-encoded — by construction rather than by care.** That is the invariant, and the property test in *Tested against* item 1 checks it. On success the base becomes the document as it was when the save was taken; changes typed while the save was in flight stay composed against that new base.

**Both write paths ask whether the folder is still the vault's (2026-12-31, task #399; NFR-REL-01; not built, waits for the owner under plan §8 D1).** Before step 1, and again after step 4's re-hash directly before the rename, serat-vault checks that the vault's folder is there and is the one that was opened. It says no only when the folder is missing, or when neither of the two proofs taken at the opening is found, so that a healthy vault is not refused. At a no the save fails with `Io`, nothing is written, the base does not move, and no missing folder is created at or above the root. Without this, a note saved while its drive was away was written into the empty mount point and answered as saved. The check, its cost and what it leaves open are in architecture §3.4, *When the vault folder goes away while the vault is open*.

`write_file` keeps exactly one job: **creating** a note (`base_hash: None`, FR-VLT-11). A new folder is not a note and does not go through it: it uses `create_folder` (`contracts/ipc.rs`), which writes no content. The editor never calls `write_file` for an existing file. Saves are triggered by 1 s of idle, **by a change that has waited 1.8 s (below)**, by blur, by closing the note, by the save command, and **by closing the window or switching the vault**: on `app://closing` for its vault, the editor issues the pending patch set through `save_patch` at once, awaits it, and calls `flush_ack`, and serat-app waits at most 2 s for that ack before the vault closes (architecture §3.1.1 item 6, task #63; NFR-REL-01, FR-EDT-01). None of them runs on the keystroke path (goal 2): the save is an asynchronous IPC call, and the keystroke never waits for it.

**The 2 s bound (owner's decision, 2026-12-31, task #374; NFR-REL-01).** With the idle trigger alone, every change restarted the second, so typing without a pause was never saved and a crash could lose all of it. The owner chose a save at least every 2 s while the user types, and did not choose to bring the crash journal (FR-PLT-04, P5) forward.

- **The clock runs 1.8 s,** under the 2 s the owner was promised, so that a late timer and the write itself still fit inside it.
- **The clock starts at the oldest change not yet sent to a save.** Later changes do not restart it. A save that takes the pending changes stops it, whatever triggered that save, and the next change starts it again. The idle trigger stays as it was.
- **One save at a time still holds.** If the clock runs out during a save, the changes go in the save that follows it. **A kill or freeze therefore loses at most the last 2 s of typing plus the time of the save in progress, except while saves fail with `Io` and for text that cannot be saved (both below).** A save that hangs lengthens that time, and nothing here limits it.
- **The clock never retries text that cannot be saved as it is:** a `StaleHash` or an open conflict, `LineEndingsWouldFuse`, `InvalidPatch`, `NotWritable`, any other refusal except `Io`, a deleted note, or an editor that is closing. Each behaves as it did before, and a crash loses such text however old it is.
- **After an `Io` failure the clock starts again for as long as unsaved text remains, whether or not anyone is typing.** `Io` says nothing about the text: another program may have held the file for a moment. The clock tries once more 1.8 s after each failed attempt, until a save succeeds or the text can no longer be saved as it is. **While saves fail with `Io`, the bound does not hold:** a crash loses everything since the last save that succeeded. If the cause stays, such as a full disk, every attempt writes a temporary file beside the note and removes it. That is accepted, because unsaved text is the worse outcome.
- **A save during typing changes only the base.** It touches neither the document, the undo history (it is not an undo boundary), the selection nor a composition in progress. Text still being composed is saved as it stands in the buffer, and the next save corrects it.

**What saving during typing costs, and what was ruled (task #374).**

- **NFR-PRF-03 and the WAL checkpoints: no change.** As long as a save is quicker than the timers, saves started by a timer are at least about 1 s apart, and prf03 already saves the hub note at a 1 s gap, which is harsher than 2 s. A save that outlasts a timer is followed by the next one at once. That happens only where one save takes a second or more, against NFR-PRF-03's 50 ms, and prf03 does not measure it. The checkpoint rules hold as well (architecture §3.1.1, *Why 2 s*).
- **NFR-PRF-02: to be measured.** The save's work in the webview, and the `index://changed` it causes, now land between keystrokes. The measurement is in architecture §9.3 (*Saves during typing*).
- **The write window above comes round more often.** Each save has its own moment between the re-hash and the rename, so a note typed in steadily meets it about every 2 s.
- **Synced folders: nothing for P1, whose vault is local.** Git sees only the working tree. A client such as OneDrive may see a new version of the file about every 2 s. What it does with them is not known, and is an open question in the architecture.

### 3. External changes are edit scripts in base coordinates

serat-app records the base bytes and hash of every note open in an editor. When the watcher path reports a changed path (after the hash gate), and that path is open, and the new hash differs from the buffer's base hash, serat-app reads the disk bytes. serat-vault computes the edit script: a Myers line diff, with each replacement hunk refined to the characters that differ (common prefix and suffix trimmed), under a **50 ms deadline**. **If the deadline passes**, the changed middle becomes one hunk, after trimming the common leading and trailing lines, and that hunk is refined the same way. serat-app emits `ExternalChange { path, base_hash, new_hash, edits }` with `edits` in the base's coordinates. A disk hash equal to the base hash — Serat's own save, if echo suppression missed it — produces no event, so reconciliation needs no echo logic of its own.

**The diff compares the two texts in CodeMirror's line model.** Lines are split on `\r\n`, `\n` and a lone `\r`, terminators excluded, and every `insert` is `\n`-joined. A difference that is only a line ending therefore produces no edit, because the editor's document cannot represent one. **So a disk change that only flips CRLF↔LF yields `edits = []` with a new `new_hash`.** It is still emitted, and the front end moves its base hash to `new_hash` without touching the buffer. The base `Text` is already equal to the disk text in the line model. The next save patches the new bytes and keeps their new endings outside the patched ranges.

**If the edits cover more than half the file**, one whole-document edit is sent, because position is meaningless at that point (§3.3's fallback, kept). "More than half" is measured as `max(bytes removed, bytes added) × 2 > max(base size, other size)`. Removed and added are summed over the hunks' whole lines, each counted with one terminator, before character refinement. Taking the larger of the two sides means a note rewritten from scratch is whole-document whichever version is shorter.

**A refused registration (2026-12-31, task #391; amended the same day after review, and on 2027-01-01 by task #444: *What a refusal means*; NFR-REL-01, FR-EDT-01, FR-VLT-04).** serat-app records a note when the editor calls `note_opened`. That call is refused with `StaleHash` when the file changed after the editor read it, and until now the editor ignored the answer: it showed old text, got no `ExternalChange` for it, and each of its saves was refused. It now registers in steps. **Every decision is made after the last wait and carried out in the same turn, so nothing typed or saved meanwhile is missed.**

1. Call `note_opened` with the buffer's base hash of this moment. Wait for the answer, and then until no save of this buffer is running.
2. End here if the note is no longer the one in the editor. If the call was accepted, look at the base first, before anything else can end the run:
   - *it is still the hash that was sent:* the note is registered. Done, also if the editor has become read-only or a conflict is open meanwhile. No later run calls again. If the note was held as deleted, the file is back with the bytes of the base: the deletion is lifted and unsaved text is saved again, unless the note was reported gone once more during the call.
   - *it has moved:* release the note with `note_closed`, because serat-app counts the opens, and go on as not registered.

   If the call was refused, *What a refusal means* (below) comes first. It can end the run.
3. End here, not registered, if a refused save, a conflict or a deletion is already being handled (§2, §4), or if the editor is read-only for a vault switch or a closing window.
4. The base is no longer the hash that was sent: the editor's own save moved it. Go to 1, whatever the answer was. Otherwise, refused with anything but `StaleHash`: end, not registered.
5. `StaleHash`: read the file, and wait again until no save is running. End as in 2 and 3, and go to 1 if the base has moved. Otherwise:
   - *the file has the base's hash again:* go to 1;
   - *nothing unsaved:* apply the difference between the base and the file as §4 applies an external change to a clean buffer, in place and outside the undo history, take the hash that was read as the base, and go to 1;
   - *something unsaved:* the conflict path of §4, at the hash that was read. The text stays, and the user chooses. serat-app holds no bytes of that base, so there is nothing to ask `request_external_diff` for.

A run calls `note_opened` at most three times, and a failed read ends it. The note then stays editable and is not registered. A new run starts when its base next moves (a save, *Keep mine*, *Take theirs*), when the window gets the focus, when a refused vault switch gives the editor back, or when the clock of the next part runs out. One run at a time for each buffer.

**What a refusal means (2027-01-01, task #444; built at ebba979 but for the two cases named below).** Until the note is registered, serat-app reports nothing about it. So the answer to `note_opened` is the only news of a file that has gone, and it must not be dropped.

| Answer to `note_opened` | Then |
|---|---|
| `NotFound` | **The note was deleted,** and is treated as in a reported deletion (§4): the text stays, the notice is shown, and only the save command writes the file again. Not if the base moved or a deletion was lifted during the call, because then the note was written meanwhile: go to 1. The clock starts, so that the file's return is seen |
| `Io` | It says nothing about the file, so it is no deletion. The clock starts |
| `StaleHash`, note held as deleted | The file is back with other bytes. The deletion is lifted, unless the note was reported gone once more during the call. Then the next rule, and the steps |
| `StaleHash`, and a refused save stands with no conflict shown | **The difference is asked for at once** (§2, `request_external_diff`). No save will run to ask for it, so otherwise the text would stay unsaved and nothing would say so |
| `NotLocal`, `NotUtf8`, any other | The file is there, so it is no deletion. The run ends, and the clock does not start: only the user or another program can change this, and the window's focus or a save asks again. If the note is held as deleted, the clock does start |

- **The clock** is that of a failed save: 1.8 s, one for each editor, and no key is needed. It also starts when the read of step 5 ends with `Io` or `NotFound`. It repeats for as long as the answer is the same. It ends when another note is opened, when the note or the editor is closed, and it asks nothing during a vault switch.
- **It does not count as a failed save.** No text was refused, so the not-saved line and the clock of §2 are left alone. Nothing is at risk while it repeats: every save carries its base and is refused if the file is another.
- **The price** is one try to read a missing or unreadable file every 1.8 s while its note is open. A note that was registered when it was deleted costs nothing, because serat-app watches it.
- **`NotFound` can be believed only where a lost vault folder is not reported as one.** That is the check of #399 (architecture §3.4, rule 1), which is not in this branch. Until both are together, a drive that goes before the registration shows as a deleted note. The text stays, and nothing is written unasked.

***Not built:* the question depends on the state and not on the moment.** The code asks only directly after it has lifted a deletion. Both cases were shown by a test at ebba979. The fourth row covers them as it is written, because it does not ask whether there was a deletion:

- **The answer arrives while a vault switch holds the editor.** The deletion is lifted, nothing is asked, and when the switch is refused nothing is asked either. The typed text stays unsaved with no notice and no conflict. While the editor is held nothing is asked; the run after the switch is refused does it.
- **The question itself fails** (`Io`, or the file has gone again). The not-saved line is shown, and Serat never asks again. So the clock starts then too.

If the question ends without a conflict, the run goes to 1, because the note is still not registered.

Two consequences for the rest of the app:

- **The read of step 5 counts as a change to the buffer for the shell,** as an answer of `request_external_diff` does (`bufferTouched` in `App.vue`). Otherwise a reopen of the same note whose own read began earlier could install the older text.
- **A release and repeat counts as one more open in the quick switcher,** because each accepted `note_opened` does. That is accepted: it needs a save to land inside one call, and it moves one note slightly up a list.

**The same look before any conflict.** When `request_external_diff` answers `StaleHash`, the editor waits until no save is running. If `current_hash` is then the buffer's base, the disk equals the base, and that is no conflict. It is handled exactly as the answer "no difference" is today (`resumeAfterDiskMatches`): **the stale block of a refused save is lifted,** unsaved text is scheduled to be saved again, and the message is shown. Then a new run registers the note. Without lifting the block, no later save would go out, and nothing would say so. If the base moved but is another hash, it asks once more with the new base.

*Rejected:* going through `loadNote`, the path that opens a note. It saves first and then installs a text that was read before that save, so a save that goes through would be followed by older text in the editor. It also drops the undo history.

### 4. The front end applies one of three outcomes

| Buffer state | Outcome |
|---|---|
| No unsaved changes | Apply `edits` as one transaction marked `Transaction.addToHistory.of(false)`. The selection and the undo history are mapped through it, so the cursor on line 40 stays put and undo reaches every earlier local state. Undo does not revert the external edit: undoing someone else's change in your buffer would write it away at the next save. The base becomes the disk version. |
| Unsaved changes whose base ranges are **disjoint** from every external edit (ranges that touch count as overlapping) | Map the external changes through the local ones and apply them the same way. The base becomes the disk version, and the local ChangeSet is rebased over the external one. The buffer stays dirty, and the next save patches against the new hash. |
| Unsaved changes that **overlap** | **Conflict.** Apply nothing and keep the buffer as the user left it. Show a non-modal notice (§9.1: no modal on the write path) with three actions. *Keep mine* **re-bases the buffer onto the disk version**: the base `Text` becomes the disk text, the base hash becomes the disk hash, and the local ChangeSet is **recomputed as the diff from the disk text to the buffer**, computed in Rust by serat-vault's edit-script function (the same one §3 uses), not in the webview. The front end sends the buffer text once, on that explicit action, through `rebase_buffer` (`contracts/ipc.rs`). The next save then patches disk into exactly what the user sees. Adopting the disk hash while keeping a ChangeSet computed against the old base would splice old-base coordinates into new bytes and corrupt the file. That was the first draft's rule, and review caught it. #23's hostile test asserts that the disk bytes equal the buffer after a *Keep mine* save, **modulo line endings**: the same lines and the same characters, byte for byte, with each line ending as the disk version had it, and new lines in the note's ending. That is preserved by design, not a gap. The edit script compares in the line model, so the endings of lines the user did not touch are the disk's, and step 3 gives new lines the note's ending. *Take theirs* replaces the buffer in one **history-recorded** transaction, so undo brings back what was typed. *Compare* opens a diff. Nothing is discarded silently in any branch. |

A note deleted on disk while open keeps its buffer and shows a notice; the save command then recreates the file through `write_file` with `base_hash: None`. A recreation refused because the file is there again (`stale_hash`) lifts the deletion and asks for the difference, with the three outcomes above. Opening another note waits for a recreation that is being written, and saves what was typed meanwhile, before it leaves.

**A vault switch does not discard a buffer that is not saved (2026-12-31, task #390; NFR-REL-01, FR-EDT-01).** §2 lets the vault close after the flush or after 2 s. For a switch that is no longer enough. The old vault closes only when the editor has confirmed that its flush saved everything. After a conflict, a note deleted on disk (with or without typed text, because the buffer may be the only copy), a refused or failed save, or no answer in 2 s, the switch is refused, the old vault stays open and the buffer is as it was. Closing the window keeps §2's rule. The mechanism is in architecture §3.1.1 item 6, *A vault switch may not lose text*.

## Consequences

**Positive.** C-04 holds for the editor by construction, and it holds for CRLF, mixed endings and BOMs without a single special case. Saves and reconciliation share one coordinate system and one mapping function, so they cannot disagree about where a position is. The stale-hash guard now covers editor saves as well as view writes. A concurrent external edit either merges or becomes a visible conflict — it never becomes a lost update.

**Negative.** The front end must keep a base `Text` and a composed ChangeSet per open note. CM's `Text` is a persistent tree, so the base is shared structure rather than a copy. Composing is linear in the number of changes rather than in the size of the document, but it runs on every transaction, and the NFR-PRF-02 harness has to see it. The disjointness rule refuses some merges a character-level three-way merge would accept. That is conservative on purpose, and it is the side of the trade NFR-REL-01 wants.

**Risks.** The line-splitting rule must match CM6's exactly. If it drifts, a patch lands on the wrong line. The rule therefore lives in one Rust function with a table test shared with the front end: the same fixture strings, the same expected `{line, col}` → byte offsets, run by `cargo test` and by `npm test`.

## Objections recorded

**vue-frontend-dev** (owns the editor) was consulted on 2026-09-24 with two questions: whether the composed ChangeSet is affordable on the keystroke path for a 5,000-line note, and whether `addToHistory(false)` with history mapping yields FR-VLT-05's behaviour. **No reply had arrived when this was committed, so the objection is absent, not waived.** The place I expect it: the cost of `compose` on every transaction. If NFR-PRF-02's harness shows it, the fallback keeps the per-transaction ChangeSets in an array and composes them only at save time — the same result, with the cost moved off the keystroke. The ADR does not depend on which of the two is used.

**lead** (review of task #5, 2026-09-24) raised three blocking objections, all upheld. First, *Keep mine* as first drafted corrupted the file, because it adopted the new hash over a ChangeSet in old coordinates; it now re-bases (§4). Second, nothing ordered a save in flight against an `ExternalChange`; §2 now carries the ordering rule. Third, rendered links could navigate the app window to a remote origin; that is architecture §9.3 and T-09. The same review added the re-hash before rename, the BOM rule and the manifest citation.

## Tested against

1. **The 399 CRLF notes and 79 BOM notes of the 20k benchmark vault.** They are the case that found the defect, and they become a test: for every note in the vault, apply a random patch set through the save path and assert that every byte outside the patched ranges is unchanged (the NFR-MNT-03 property, extended to the editor). Owned by test-engineer's task #12 corpus.
2. **FR-VLT-05's acceptance case** — cursor at line 40, external edit at line 5 — in both the clean and the dirty-but-disjoint states, plus one overlapping edit that must produce a conflict and lose nothing. Task #23's hostile test.
3. **A note with a lone `\r` line ending** — the only splitting rule CM6 and a naive Rust `lines()` disagree on. **Now covered on the front-end side** by app/src/editor/patches.test.ts *(planned)* on `task/p1-21-editor` (`b87755d`), together with the one-offset-per-separator rule above. The Rust half of the shared table test must carry the same case.
4. **Patch application, as property and hostile tests**: `crates/serat-vault/src/patch_props.rs`, merged with task #33 (`5be43ed`). It covers bytes outside the patched ranges staying unchanged, the lone-`\r` ending, a CRLF+BOM note across many saves, and the stale-base and crash-mid-write cases. The edit script's own tests sit beside it in `diff.rs`: endings-only changes give `edits = []`, and the half-file fallback. **The five changes this amendment required are in `5be43ed`:**
   - the majority ending rule (`the_ending_is_the_majority_with_ties_to_the_first_and_a_lone_cr_only_alone`);
   - the insert form written as `\r\n`, with a test that asserts the written bytes (`an_inserted_separator_after_a_lone_cr_is_written_as_crlf_not_refused`);
   - `VaultError::LineEndingsWouldFuse` mapped to `IpcError::LineEndingsWouldFuse` (`crates/serat-app/src/error.rs`);
   - the deletion form, both refused and leaving the file untouched (`deleting_the_text_between_a_lone_cr_and_an_lf_is_refused_with_the_line`, `the_refused_fuse_leaves_the_file_untouched_through_the_write_path`);
   - the 50 ms deadline's one-hunk fallback (`diff.rs`, through `edit_script_within` with `Duration::ZERO`).
