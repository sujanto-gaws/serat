# Screen: Editing a table cell

Serves: FR-VIW-01, FR-VIW-05, FR-VIW-06, FR-VIW-07, FR-VIW-08, FR-EDT-08, FR-VLT-06, FR-VLT-12, FR-BIN-19, NFR-USE-01, NFR-USE-02, NFR-PRF-02 · US-13, US-14, US-43
Design basis: ADR-0008 Amendment 1 and its narrowing for views, architecture.md §6 and §9.1, `contracts/ipc.rs` `QueryAnswer` and `CellAnchor`, `../query-block.md`, components.md §9.

**Status: design only.** Building waits for the owner's P1 week (P2 plan §8, D1) and for the two-pane undo design (*Open*, below). This file extends the table of `query-block.md`; list, board, calendar and gallery stay read-only.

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
- Kept text lives for the session. It is lost on close without a prompt, as any uncommitted field is. A held edit is different: it was committed (*Open*, below).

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

The mechanism is ADR-0008 Amendment 1 §5. What the user sees:

- While a text editor is open, `⌘` `Z` is the input's own undo.
- With a cell focused, `⌘` `Z` undoes the newest view write of the session, wherever it was made. The block says what changed: `Undid status of Alpha.` If that row is shown, its cell is focused.
- **The newest write is still held:** it is cancelled and never sent. **Still in progress:** the undo waits for it, then undoes it. In neither case does that press reach the write before.
- In the editor, `⌘` `Z` on an open note steps back through its history, where the cell write is one step of its own.
- **Already undone in the editor** (the note's hash is the one before the write): the entry is dropped and the block says `status of Alpha was already undone in the editor.` Nothing else is undone by that press.
- Nothing to undo: `Nothing to undo in tables.`

A refused undo changes nothing and never falls through to an older write on the same press. Whether it blocks older ones depends on whether it can ever succeed:

| Refusal | Message | The entry |
|---|---|---|
| Typed in the note since | `You've typed in this note since. Undo in the editor.` with `Open note` | Stays and blocks older ones |
| `NotLocal` | `Alpha is stored online only, so nothing was undone. Open the note to download it.` | Stays and blocks |
| `Io` | `Couldn't undo: <message>. Nothing was changed.` | Stays and blocks |
| `StaleHash` | `The note has changed since, so nothing was undone.` | Dropped with that note's older entries, which cannot succeed either |
| `NotFound` | `Alpha is gone, so nothing was undone.` | Dropped likewise |

After a dropped entry the next press takes the newest one left. Redo follows the same rules.

## A note that is open

- **In this editor** (also the note that holds the query): the write is applied to the buffer in the same frame as the reply. No reload prompt; unsaved text is kept; the caret does not move. An overlapping unsaved edit takes the conflict notice (`external-change-notice.md`), and the cell shows the value on disk.
- **In another pane** (FR-EDT-09): both show the new value and one undo reverses both (FR-EDT-08). The behaviour is required; its mechanism is not designed yet (below).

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

## IPC data needed

The architect owns the contract.

| Need | In `contracts/ipc.rs` today? |
|---|---|
| `write_field` with `WriteFieldArgs`, `FieldWriteOutcome`, `CellRefusal` (architecture.md §6.4) | No |
| For an asset row, the sidecar's path (`source.path` is the asset's, and the anchor has only a note id) and whether the sidecar is local | No |
| The field key of each column that is a plain note field, absent for attributes, `let`, rollups (`QueryColumn` has only a display name, which is not a key) | No |
| The type name of each row's note, to read kind, `values` and `default` from the registry of `inline-fields.md` | No |
| `default` in that registry's field | No |
| Whether the row's note is local (`QueryRowSource`) | No |
| `NotLocal` among `write_field`'s errors (§6.4 does not list it) | No |
| Anchor (`base_hash`, `field_id`, `raw`, `count`), `patchable`, `save_patch` for undo | Yes |

The query refreshes on `index://changed` as now; the registry as in `inline-fields.md`.

## Open

- **Two panes.** ADR-0008 leaves the shared undo history undesigned and the PRD blocks the cell-editing task on it. This spec states only what the user must see.
- **A held edit at close.** Sending it means waiting for the index to re-read the row, which the close flush does not do and ADR-0008 does not rule. The architect's to decide; the requirement here is that it is not lost silently.
