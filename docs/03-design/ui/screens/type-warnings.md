# Screen: Type warnings on the open note

Serves: FR-STR-01, FR-STR-02, NFR-PRF-02, NFR-USE-01, NFR-USE-02, NFR-USE-03 · US-09
Design basis: ADR-0021 decision 1, decision 4 and Amendment 1, `Reader::violations` (crates/serat-index/src/registry.rs), components.md §5 and §9, `query-block.md` (warning band), `external-change-notice.md` (hide, never lose), `inline-fields.md`.

## The idea

The note's type has something to say about this note, and says it under the note, like a remark at the foot of a page. It names the note and the field, leads to the place, and never asks to be dealt with. It can be put away but not made to forget: the fact stays until the note or the type changes.

```
┌ editor pane, Alpha.md ─────────────────────────────────────────┐
│  due:: soon                                                    │
│  …                                                             │
├────────────────────────────────────────────────────────────────┤
│▌Alpha, project: due is not a date; owner is missing; 1 more    │
│                                        [ Show all ]  [ Hide ]  │
└────────────────────────────────────────────────────────────────┘
  status strip
```

## Where it sits

A bar at the **bottom of the editor pane**, above the status strip, one per pane that shows the note. It is the warning band of the query block: `accent-secondary-bg`, a 3px left rule in `accent-secondary`, `text-primary`, `typography.ui`, padding `space.3` by `space.5`, a `border-hairline` above.

- **At the bottom, so that no text moves** when it appears after a save: the writing stays put and only the scroller gets shorter. If the caret line was in view, it stays in view in the same frame. The scroll margins of `editor.md` are unchanged.
- It is part of the layout, not an overlay, so it covers no text. It does not take focus.
- In split mode it spans both halves of the note's pane. The conflict notice stays at the top; both can show.
- A note with no warnings has no bar, and the pane is as today.

Why not the status strip alone: it belongs to the window, and FR-STR-01 asks for the warning on the note. The strip holds the hidden form (below).

## Closed and open

**Closed** (default): the note's name, its type, and the first two warnings in short form, then `N more`. With one warning it shows that warning's full sentence. The line is cut with an ellipsis before the buttons are.

**Open** (`Show all`, then `Show fewer`): a heading `Alpha, a project note` and one row per warning, each with its button. At most 8 rows high, or 40% of the pane if that is less; the list scrolls inside the bar.

**Order:** the type's declared field order, as the index returns it. **Grouping:** one row per field and kind. Several bad items of a list, or several bad values of one key, share a row: `due has 5 values that are not dates: “soon”, “later”, “tbd” and 2 more.`

## Wording

The same function words these rows and the tooltips of `inline-fields.md`, so one fact is never said two ways.

| From the index | Sentence | Short form | Button |
|---|---|---|---|
| `NotCoercible` | `due is not a date: “soon”. It is kept as text.` (`not a number`, `not true or false`) | `due is not a date` | `Go to` |
| `Missing` | `owner is required and missing.` | `owner is missing` | `Add`, or `Go to` when the key is there with no value |
| `NotInValues` | `status is “activ”. It can be active, waiting or done.` More than six: the first five, `or one of 7 others` | `status is not a listed value` | `Go to` |
| `SeveralValues` | `status has 3 values, and project allows one.` | `status has 3 values` | `Go to` (each press, the next one) |
| `TypeCase` | `No type “Project”. Did you mean “project”?` | the same | `Go to` (the `type` line) |

A value is cut at 40 characters. Field and type names are as written.

**Task-line fields are never reported** (ADR-0021 Amendment 1 §1). A required field written only on a task is therefore missing, and the row says so: `owner is required and missing. The one on a task belongs to the task.`

A key that the type does not declare is not a warning (FR-STR-01). Its dotted underline says only that.

## With the underlines of `inline-fields.md`

- **One warning, two views.** The underline marks the span; the bar names it. `Go to` lands on the underlined span. The bar's count is the only count.
- **The bar states the saved note; the underline states the buffer.** While the buffer is dirty, or the answer's hash is not the buffer's base hash, the bar ends with `(as last saved)` in `text-secondary`. It never claims to be current when it is not. The next answer replaces it.
- **A value being typed is not newly reported.** An autosave can index `2026-0`. A `NotCoercible` or `NotInValues` row that was not shown before is held back while the caret is in that value, as the underline is.
- Properties have no underlines (`inline-fields.md`), so a warning about a property appears only here.
- The front end does not work out violations itself. A second set of rules could disagree with the index.

## Going to the place

Positions come from the buffer, by the scanner of `inline-fields.md` and the properties reader; the index answer carries none.

- **A value:** the first occurrence outside task lines with that key and literal; the value is selected. Both properties and body count.
- **The key with no value** (`status:`): the caret goes after the colon.
- **Several values:** each press goes to the next occurrence, wrapping.
- **Gone from the buffer** (edited since the save): the caret does not move; `status is no longer there. It updates after the next save.` is announced.

**`Add`** (missing only) inserts `owner: ` in the properties at the place FR-VIW-08 gives (after the nearest earlier declared key the note has, else before the nearest later one, else before the closing `---`; a note without properties gets a block) and puts the caret after it. A declared scalar `default` is filled in and selected. It is an ordinary editor edit made because the user asked: one undo step, saved as typing is, no view write. Where the start of the file is a `---` that is not a properties block, or the buffer is read-only, the button is `Go to` and goes to the top.

## When it changes and disappears

| Event | The bar |
|---|---|
| Note opened | Asks; appears when the answer has warnings |
| Save indexed, `index://changed`, type note saved | Asks again; rows change in place (FR-STR-02: within a second) |
| Last warning fixed | Goes, with no success message |
| Type is being re-coerced (`checking`) | Keeps the last rows with `Types are updating.`; with none, no bar |
| Index not ready or rebuilding | No bar |
| Request fails | Keeps the last rows, `(as last saved)`; asks at the next event |
| Another note in the pane | That note's answer only; a late answer for the old one is dropped |

No bar is not a claim that the note is valid. When asked (below) while unchecked, it says `This note hasn't been checked: the index is not ready.` or `Types are updating.`, and with nothing wrong, `No type warnings.`

Missing rows for an open note are never invented from the buffer: a new note gets its warnings after its first save.

## Hiding

`Hide` puts the bar away for that note until the app closes. The status strip then shows a text button, after the save state: brass 6px dot and `3 type warnings`, which brings the bar back. New warnings change the count and do not reopen it. No setting or button dismisses a warning for good: it goes when the note or the type is fixed.

## A broken type note

- **The type note is open.** The same bar lists what the index refused or noted, heading `project.md, a type note`, one row per problem in the core's words (`entry 2 refused: “x” is not a date`, `another type note with a lower path declares project`). `Go to` goes to the `fields` line; the problems carry no position.
- **A note of a type with a refused entry.** One last row: `project.md has problems, so some fields may not be checked.` with `Open type note`.
- **A type note that declares nothing usable** (no valid `fields`): `project.md has problems, so this note is not checked.` with `Open type note`.
- A note whose `type` no type note declares shows nothing: that is not an error (ADR-0021 decision 2).

## Keyboard

| Action | Binding |
|---|---|
| Next or previous warning in the buffer | `F8`, `Shift` `F8` (commands `editor.next-type-warning`, `editor.previous-type-warning`); works with the bar hidden and announces the sentence |
| Open the bar and focus it | Command `Show type warnings` (`note.type-warnings`), no default chord; `Tab` from the editor also reaches it |
| Move between rows | `↑` `↓`; `Home` `End` |
| Act on the row | `↵` (its button) |
| Close the open list | `Esc` |
| Hide the bar | `Esc` when closed and focused, or `Hide`; focus returns to the editor |

`Esc` in the editor is untouched, as for the conflict notice. After `Go to` or `Add`, focus is in the editor.

## Accessibility

- A `region` labelled `Type warnings, Alpha`. Rows are a list; each button's name includes the field (`Go to due`, `Add owner`).
- A polite live region says, once when the set of warnings changes: `Alpha: due is not a date. owner is missing.` with at most three, then `and N more`. Silent on redraws, on returning to the note and while typing a value.
- `Show all` carries `aria-expanded`.
- Both themes: `text-primary` on `accent-secondary-bg` is 14.35 and 8.79; `text-secondary` 6.76 and 5.32; focus ring 7.66 and 5.40. Meaning is in the words; the rule and fill only repeat it. Targets 24px. No motion.

## Responsive rules

Under 32em of pane width the closed bar shows `Alpha: 3 type warnings` and the buttons; the open rows put the button under the sentence.

## Performance (NFR-PRF-02)

Nothing runs on a keystroke. The request follows a save or an index change and is never awaited by typing. Finding positions happens on a press.

## IPC data needed

The architect owns the contract. **Nothing here is in `contracts/ipc.rs`.**

`note_warnings(path) -> IndexRead<NoteWarnings>`, read in one snapshot; asked on opening a note and on every `index://changed`.

| Field | For | Exists in the index today |
|---|---|---|
| `indexed_hash` | `(as last saved)` | `notes.hash`, not returned by `violations` |
| `type_name`, `type_note_path` | heading, `Open type note` | path by name needs `type_notes` |
| `checking` | types updating; `violations` answers an empty list for a stale type, which reads as valid | the stale mark, not returned |
| `warnings` | the rows | `Reader::violations` |
| `own_problems` | the open note is a type note | `Reader::type_notes` |
| `declaration`: complete, has refused entries, or unusable | the two rows about a broken type | No: `problems` are strings that do not tell a refused entry from a notice |

Field order, `values` and `default` come from `type_registry` (`inline-fields.md`).
