# Screen: Editing a table cell

Serves: FR-VIW-01, FR-VIW-05, FR-VIW-06, FR-VIW-07, FR-VIW-08, FR-EDT-08, FR-VLT-06, FR-VLT-12, FR-BIN-19, NFR-USE-01, NFR-USE-02, NFR-PRF-02, NFR-REL-01 · US-13, US-14, US-43
Design basis: ADR-0008 Amendment 1, its narrowing for views and Amendment 2 (in review), architecture.md §6 and §9.1, `contracts/ipc.rs` `QueryAnswer` and `CellAnchor`, `../query-block.md`, components.md §9.

**Status: design only.** Building waits for the owner's P1 week (P2 plan §8, D1). It no longer waits for two panes (ADR-0008 Amendment 2 §1). This file extends the table of `query-block.md`; list, board, calendar and gallery stay read-only.

## The idea

The table still reads as part of the page. It shows no input boxes until a cell is asked for. A cell has one mark at a time, in the colours the app already uses: brass for not yet written, rust for refused. A refused value is never thrown away, and nothing is retried unasked.

```
  title        status          due
  ─────────────────────────────────────────
  Alpha        ┌─────────────┐ 2026-03-04
               │ done      ▾ │                editing
               └─────────────┘
  Beta       • done            2026-04-01     brass dot: being written
  Gamma      • done            2026-05-02     rust dot: refused
             ┌───────────────────────────────────────┐
             │ The note changed, so nothing was      │
             │ written. It now says “waiting”.       │
             │ [ Write “done” ]  [ Discard ]         │
             └───────────────────────────────────────┘
```

## Which cells can be edited

A cell is editable when it has an anchor, `count` is 0 or 1, its row's note is patchable and local, and its column is a scalar field. A missing value is editable only if the note's type declares the key as a scalar (FR-VIW-08).

| Not editable | Reason shown |
|---|---|
| `let`, computed expression, rollup, result of `group by` | `This value is computed by the query.` |
| File attribute (`file.name`, `file.path`, dates and the like) | `This comes from the file itself.` |
| `due`, `owner`, `est` or text of a task row, or done state | `This belongs to a task. Edit it in the note.` |
| List value or list field, flow or block | `Lists can't be edited here.` |
| Key repeated in the note (`count` above 1) | `The note has 3 status fields, so there is no one value to change.` |
| Block or multi-line scalar (known only when the write refuses) | `This value runs over several lines and can't be edited here.` |
| Asset without a sidecar (`patchable` false) | `This file has no metadata note.` |
| Missing value the type does not declare, or an untyped note | `The note's type has no field “x”, so a table does not add it.` |
| Online-only note | `Stored online only. Open the note to download it.` |

**How it shows.** At rest, nothing: a lock on most cells would be noise.

- Pointer over an editable cell: a 1px `border-input` box. Over a read-only cell: no box.
- Keyboard focus: an editable cell has the usual solid 2px `border-focus` ring; a read-only cell has the same ring **dashed**.
- Asking to edit a read-only cell (`F2`, `Enter` on a cell without a link, or a second click) opens the cell message with the reason and `Open note`. Where there is no note to open (folded rows), the button is absent.
- An online-only row also carries the cloud mark (components.md §1) after its note link.

Ticking a task is FR-VIW-10 (P3) and is not offered here; `CellTarget::Task` is only sketched in architecture.md §6.4.

## Starting and ending an edit

| Action | Keys and pointer |
|---|---|
| Focus a cell | Arrows as in `query-block.md`; one click on a data cell |
| Edit | `F2` on any cell; `Enter` when the cell holds no link; a click on the already focused cell; double-click |
| Open the cell's link | `Enter` or click on the link, as before |
| Commit, stay on the cell | `Enter` |
| Commit and move right or left | `Tab`, `Shift` `Tab` (no editor opens on the next cell; in the last or first column focus stays on the cell) |
| Cancel | `Esc` once; the next `Esc` leaves the result |
| Focus moves to another element in the window | A text editor commits a changed value; a choice list cancels |
| The window loses focus | Nothing: the editor and its draft stay |
| Undo and redo of view writes | `⌘` `Z`, `⌘` `⇧` `Z` with a cell focused |

This changes one rule of `query-block.md`: a click on a data cell now focuses the cell and no longer reveals the source. A click on a header, group row, warning or empty part of the block still does, and `⌘` `⇧` `↵` still puts the caret in the source.

**Changed** means different from the text the editor opened with. An unchanged value writes nothing, with one exception: a pre-filled `default` that was not touched is written on `Enter` or `Tab`, and never by focus moving away.

During IME composition, `Enter`, `Tab` and `Esc` belong to the input method: nothing commits or cancels. Typing a character on a focused cell does not start an edit, so a stray key never leads to a write.

## The editor, by kind

The editor sits inside the cell at the row's height, so a windowed table's arithmetic and column widths do not change; long text scrolls inside it. It opens with the literal as written (`anchor.raw`), all selected.

| Kind (from the declaration, else the column) | Editor | Checked before sending |
|---|---|---|
| Text, `any`, link | One-line text input. A link is edited as written, `[[Ann]]` | No line break |
| Number | The same, right-aligned, `inputmode="decimal"` | `coerce::number` |
| Date | The same, placeholder `YYYY-MM-DD`. No native picker: it reformats by locale and differs between webviews | `coerce::date` |
| Boolean | Choice list `true`, `false` (and `Clear`). The cell still shows `✓` or `✗` | n/a |
| Enumeration (`values`) | Choice list of the declared values in declared order (and `Clear`); typing jumps to a value. A current value outside the list is shown above it as `now: activ` | n/a |
| List | None; read-only | n/a |

A choice list is a `listbox` in the overlay recipe (components.md §5), placed under the cell, or above if there is no room, outside the table's scroll box. `↑` `↓` move, `Enter` picks and commits, `Esc` cancels. Scrolling closes it.

**Clear** is an empty input committed, or `Clear` in a list. It is offered where there is a value. A frontmatter key stays with no value; clearing an inline field is refused by the core, and the message says `An inline field can't be emptied here. Remove it in the note.`

**A value that does not fit** keeps the editor open with a wavy `accent-error` underline and the cell message (`“next week” is not a date. Use YYYY-MM-DD.`). Nothing is sent. `Esc` restores the old value. If focus leaves, the cell keeps the typed text as refused. The same applies to the core's `InvalidValue`, with its message.

**A pasted line break** is refused with `A cell holds one line.`; an input element would otherwise drop it silently (FR-VIW-05).

**A current value that does not coerce** shows as in `query-block.md` and is editable: the input holds the raw text.

**A missing field** (FR-VIW-08) is edited like any other. The cell message is not used to ask first; the core puts the key at its declared place in the frontmatter. A declared `default` pre-fills the editor, selected, and is written only on `Enter` or `Tab` (or once edited).

## Writing

| State | Cell shows | Spoken |
|---|---|---|
| Writing | The new value, brass 6px dot at the leading edge | nothing |
| Held: an earlier write to this note is not yet indexed (ADR-0008 §3) | The same | nothing |
| Written | The new value, no mark | `status of Alpha saved.` |
| Refused | The **typed** value, rust 6px dot, and the message while the cell has focus | the message, assertively |

No spinner, no toast, no modal (architecture.md §9.1). The dot is drawn over the leading edge of the cell, so no width or height changes. The rest of the table stays usable.

- A query re-run that arrives while an editor is open is drawn after it closes. **A commit sends the anchor the editor opened with**, never a re-run's, so a change made meanwhile is refused and not overwritten. The one exception is a held edit, re-anchored as ADR-0008 §3 says.
- After the re-run a saved row may sort elsewhere: focus follows the row. If it no longer matches the query, focus stays at its position and the block says `Saved. Alpha no longer matches this query.` in the line under the table until the next action.
- Held edits, drafts and refusals are kept by (block, note path, task id, field key), not by column name (names are not unique) or DOM node, so scrolling a windowed table, sorting, or the caret passing through the block loses none. The row with an open editor stays in the DOM, as the row with the tab stop does. A refusal whose row has left the result is listed under the table with its note's name and `Discard`.
- **While Serat is closing** (from `app://closing`, a vault switch included), cells take no new edit, as the editor takes no typing: no key or press opens an editor or toggles a value, and an editor already open takes no more input. No message is shown. After a refused vault switch, an editor that was open takes input again with its draft, and refusals already shown stay.
- Kept text lives for the session. An uncommitted draft and a refusal already shown are lost on close, and on a vault switch that goes through, without a prompt. An edit still held or still being written, or refused during the close, is recorded (*Edits that were not written*, below).

## Refusals and failures

The cell message is non-modal, under the cell (the box of *Windowed tables*), `accent-error-bg` with an `accent-error` rule, moves no layout, and closes when focus leaves or on `Esc`; it returns when the cell is focused again. `Discard` shows the note's value again.

| Outcome | Message | Actions |
|---|---|---|
| `StaleHash` | `The note changed, so nothing was written. It now says “waiting”.` (after the refresh; `It has no status now.`) | `Write “done”` (with the new anchor), `Discard` |
| `RangeMoved` | `The note was read again, so nothing was written.` | `Try again`, `Discard` |
| `NotEditable` | The core's message | `Open note`, `Discard` |
| `InvalidValue` | The core's message | `Edit`, `Discard` |
| `IndexNotReady` | `The index is not ready, so nothing was written.` | `Try again`, `Discard` |
| `Io` | `Couldn't write: <message>`. If the path is under `.serat/prewrite/`: `The safety copy couldn't be written, so the note was not changed.` | `Try again`, `Discard` |
| `NotFound` | `The note is gone.` | `Discard` |
| `NotLocal` | `Stored online only. Open the note to download it.` | `Open note`, `Discard` |
| `LineEndingsWouldFuse`, `NotUtf8`, `NotWritable` | The editor's wording for each | `Open note`, `Discard` |

After `StaleHash` or `RangeMoved` the view re-runs its query (FR-VIW-07). No outcome is retried without a press.

## Undo (FR-EDT-08)

The mechanism is ADR-0008 Amendment 1 §5, completed by Amendment 2 §2. An undo from a table saves at once and never downloads. The list belongs to the open vault and is emptied when another opens; a new view write empties the redo list. What the user sees:

- While a text editor is open, `⌘` `Z` is the input's own undo.
- With a cell focused, `⌘` `Z` undoes the newest view write of the session, wherever it was made. The block says what changed: `Undid status of Alpha.` If that row is shown, its cell is focused.
- **The newest write is still held:** it is cancelled and never sent. **Still in progress:** the undo waits for it, then undoes it. In neither case does that press reach the write before.
- In the editor, `⌘` `Z` on an open note steps back through its history, where the cell write is one step of its own.
- **Already undone in the editor** (the note's hash is the one before the write): the entry is dropped and the block says `status of Alpha was already undone in the editor.` Nothing else is undone by that press.
- Nothing to undo: `Nothing to undo in tables.`

A refused undo changes nothing and never falls through to an older write on the same press. Whether it blocks older ones depends on whether it can ever succeed:

| Refusal | Message | The entry |
|---|---|---|
| Typed in the note since, or unsaved text in a note opened after the write | `You've typed in this note since. Undo in the editor.` with `Open note` | Stays and blocks older ones |
| `NotLocal` | `Alpha is stored online only, so nothing was undone. Open the note to download it.` | Stays and blocks |
| `Io` | `Couldn't undo: <message>. Nothing was changed.` with `Skip` | Stays and blocks until it succeeds or `Skip` is pressed |
| `StaleHash`, or an external change applied to the open note since | `The note has changed since, so nothing was undone.` | Dropped with that note's older entries, which cannot succeed either |
| `NotFound` | `Alpha is gone, so nothing was undone.` | Dropped likewise |

`Skip` drops that note's entries, as for `StaleHash`: the older ones cannot succeed without the one skipped. It undoes nothing itself. After a dropped entry the next press takes the newest one left. Redo follows the same rules.

## A note that is open

- **In this editor** (also the note that holds the query): the write is applied to the buffer in the same frame as the reply. No reload prompt; unsaved text is kept; the caret does not move. An overlapping unsaved edit takes the conflict notice (`external-change-notice.md`), and the cell shows the value on disk.
- **Panes** come with FR-EDT-09, and the two-pane clause of FR-EDT-08 with them. P2 keeps one buffer per note, so a write stays one undo step however many panes show it.

## Online-only notes

A cell write never downloads (ADR-0018: only an explicit open does). The cell is read-only with the reason above. A note evicted after the row was read answers `NotLocal`.

## Accessibility

- The table stays `role="grid"`; each data cell has `aria-readonly`, and a read-only cell's reason is its `aria-describedby` text.
- The input or list is labelled `status, Alpha` and described by the kind (`date, YYYY-MM-DD`). Opening it moves focus into it; closing returns focus to the cell.
- The cell message is a non-modal `dialog` whose buttons are reached with `Tab` from the refused cell; a cancel of the message returns to the cell. The dot has hidden text `saving` or `not saved`.
- One Tab stop for the result is unchanged while nothing is being edited.
- Rust and brass dots differ in the hidden text and the message, not only in colour: a refused cell also has a dashed `accent-error` underline under its value.
- Targets are at least 24px high. No motion.

## Responsive rules

As `query-block.md`: no column is hidden. The message and choice list are at most `min(24em, block width)` and are kept inside the block's width.

## Edits that were not written

On closing, Serat first saves typed text, then tries the held edits within the close's existing 2 s. The front end sends the list of held edits each time it changes, so serat-app has it before a close begins. What is left is recorded in a new file outside the vault (ADR-0008 Amendment 2 §3). Nothing is written to a note by itself: it may have changed. Serat never deletes one of these files; only `Dismiss` and `Remove` do.

The notices below are non-modal (components.md §5), take no focus and are announced politely. They say the **file's place**, its full path, in mono, wrapping, selectable, with a `Copy path` button. The one exception is the card for a list that could not be saved, after a vault switch: it is announced with `role="alert"` and has no place.

### This vault's edits

Shown at each open of the vault until dismissed.

```
  Not written before Serat closed
  Alpha: status was not set to “done”.        [ Open note ]
  Beta: due was not cleared.                  [ Open note ]
  2 more edits did not fit and were not kept.
  Kept in /…/Serat Unwritten Edits/1a2b….json  [ Copy path ]
                              Dismiss deletes this record.
                                              [ Dismiss ]
```

- **An edit that may have been written** (`maybe_written`: the write was still running when Serat closed) does not say "was not". Its row reads `Alpha: status may or may not have been set to “done”. Check the note.`, or `Beta: due may or may not have been cleared. Check the note.` `Open note` is the way to check. A notice with such a row is titled `Check these table edits`, and announced as `1 table edit needs checking.` (`N table edits need`).
- **Values are whole.** One 256 KiB bound covers a close's edits together, and no value is cut. A long value shows three lines and `Show all`; its text is selectable, so it can be copied before dismissing.
- **Edits that did not fit** get the line above, only when the number is above 0 (`1 more edit did not fit and was not kept.`).
- **Several files** (one per close) share one notice, each file's rows above its own place. `Dismiss` deletes exactly the files shown.
- `Open note` leaves the notice. `Esc`, with the notice focused, returns to the editor and leaves it. More than 6 rows scroll.
- Announced as `1 edit was not written before Serat closed.` (`N edits were`), counting those that did not fit.
- **If the file could not be saved** and serat-app holds the list in memory, the place line reads `Not saved to a file. Copy what you need before quitting Serat.`

### A file that cannot be read

It stays where it is. It is reported once per run of Serat, at launch, in whatever vault opens first, until `Not now` or `Remove`. Which vault it belongs to and what it holds cannot be known, so the line gives no folder and no counts: `Serat couldn't read a file of unwritten edits. It has been left as it is.`, then the place, `Remove` and `Not now`.

### A vault that is not at its old folder

One line per old folder, once per run of Serat, in whatever vault opens first. No values: another vault's text is not given to this window.

```
  2 table edits belong to a vault that isn't at /Volumes/Work/Notes.
  If its drive isn't connected, choose Not now: they are offered when you open it.
  Kept in <path>  [ Copy path ]                  [ Remove ]  [ Not now ]
```

A folder that was moved, renamed or deleted does not get its edits back by itself. The user opens the file, which is readable text, and types them again.

### A list that could not be saved, after a switch to another vault

Reported at once when the other vault is shown, as a non-modal card where the launch line for a missing vault appears. It takes no focus and is announced with `role="alert"`. No values: they belong to the other vault.

```
  2 table edits from /Users/…/Notes couldn't be saved to a file.
  Open that vault before quitting Serat to see them. If you quit first,
  they may be lost.
                                                        [ Close ]
```

One edit reads `1 table edit from … couldn't be saved to a file.`, with `to see it` and `it may be lost`. The folder is in full, mono, wrapping. There is no `Not now` (it cannot be put off) and no `Remove` here. `Close`, or `Esc` with the card focused, hides the card and keeps the list; it is reported again after a later switch while it is still only in memory. `Show unwritten table edits` lists it, with `Not saved to a file.` in place of the path and `Remove`, confirmed as below. Serat tries to save it again at each later close and at quit; once saved, the rules above for a file apply.

### Remove and Not now

- **`Remove` does not delete at once.** The line becomes `Remove the only copy of 2 edits for /Volumes/Work/Notes? Open the file first if you need the values.` with `Delete` and `Keep`; focus goes to `Keep`, and `Esc` keeps. For an unreadable file: `Remove this file? Serat couldn't read it, so what will be lost is unknown.`
- **`Not now` keeps the file and stops the launch line for it**, at this and later launches. It does not delete, and it does not hide anything elsewhere: the command still lists the file, and opening its vault at the old folder still shows the notice above. A later close that leaves a new file is reported at each launch, as above, until it is put off or removed. Beside the buttons: `Not now keeps the file. Show unwritten table edits lists it.`

### Show unwritten table edits

A palette command (`edits.unwritten`), with no default chord. It opens a non-modal dialog, as the refused-names panel does, listing every file in the folder, also those put off with `Not now`.

| File's vault | The row shows | Actions |
|---|---|---|
| This one | The edits, as in the notice; omitted count; place | `Open note`, `Dismiss` |
| Another, folder present | Folder, number of edits and of omitted ones, place; `Open that vault to see them.` | `Remove` |
| Another, folder not found | The same without that sentence; `Vault not found at this folder.` | `Remove` |
| Unreadable | `Couldn't read this file.`, place | `Remove` |

Values from another vault are not shown. Empty: `No unwritten table edits.` `Tab` reaches every action; `Esc` closes and returns focus. `Remove` confirms as above.

**Untrusted text.** Note names follow the file-name rule of `search-panel.md`, *Hits in binaries*; values and keys follow its prose rule, each in its own `<bdi>`.

## IPC data needed

Ruled in architecture.md §6.4; they land with `write_field`.

| Need | Ruled as | In `contracts/ipc.rs` today? |
|---|---|---|
| The write and its refusals, `NotLocal` among its errors | `write_field`, `WriteFieldArgs` (with the edit's `edit_id`), `FieldWriteOutcome`, `CellRefusal` | No |
| The key of a column that is one scalar field | `QueryColumn.field_key`, null otherwise | No |
| The file a write goes to (an asset's sidecar) | `QueryRowSource.note_path`; `WriteFieldArgs.path` is this, never `path` | No |
| Whether that file is local, and its type | `QueryRowSource.note_local`, `type_name` | No |
| Undo that never downloads | `SavePatchArgs.local_only` | No |
| Held edits, reported before a close | `report_held_edits { vault_id, edits }` (`edit_id`, `path`, `field_key`, `value`, null for a cleared cell): the whole list each time it changes, one call at a time | No |
| The notices and the command's list | `unwritten_edits` (per file: `id`, place, vault folder, open vault or not, present, readable, counts, the omitted count among them; folder and counts null when unreadable; edits for the open vault only, each with `maybe_written`) | No |
| `Dismiss` and `Remove` | `dismiss_unwritten_edits(ids)` | No |
| `Not now`, remembered across launches | `put_off_unwritten_edits(ids)`, and `put_off` on each entry (ADR-0008 Amendment 2 §3: an empty marker beside the file) | No |
| A list that could not be saved to a file | An entry of `unwritten_edits` whose place is null | No |
| Kind, `values`, `default` | `type_registry` | Yes; the command is built, and nothing in the front end calls it yet |
| Anchor (`base_hash`, `field_id`, `raw`, `count`), `patchable`, `save_patch` | as today | Yes |

The query refreshes on `index://changed` as now; the registry as in `inline-fields.md`.
