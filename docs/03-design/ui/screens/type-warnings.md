# Screen: Type warnings on the open note

Serves: FR-STR-01, FR-STR-02, FR-STR-05, NFR-PRF-02, NFR-USE-01, NFR-USE-02, NFR-USE-03 · US-09
Design basis: ADR-0021 decision 1, decision 4 and Amendment 1, `Reader::violations` (crates/serat-index/src/registry.rs), components.md §5 and §9, `query-block.md` (warning band), `external-change-notice.md` (hide, never lose), `inline-fields.md`.

**Built** (#370, #379): the bar, closed and open, its words, the command and the live region. **Not built:** `Go to` (*Go to*, below), and the underlines of `inline-fields.md` with their tooltips. **Built otherwise than written here**, until the code follows: the two sentences with no list of values, the room of `(as last saved)`, the command under a cover, the description of a bar with no button, the width of a short name on a narrow line, the command's answers about a type note, unsaved edits and a failed request, and the scrolling of a short window.

## The idea

The note's type has something to say about this note, and says it under the note, like a remark at the foot of a page. It names the note and the field and never asks to be dealt with. It stays until the note or the type changes.

```
┌ editor pane, Alpha.md ─────────────────────────────────────────┐
│  due:: soon                                                    │
│  …                                                             │
├────────────────────────────────────────────────────────────────┤
│▌Alpha, project: due is not a date; owner is missing; 1 more    │
│                                                    [ Show all ]│
└────────────────────────────────────────────────────────────────┘
  status strip
```

## Where it sits

A bar at the **bottom of the editor pane**, above the status strip, one per pane that shows the note. It is the warning band of the query block: `accent-secondary-bg`, a 3px left rule in `accent-secondary`, `text-primary`, `typography.ui`, padding `space.3` by `space.5`, a `border-hairline` above.

- **At the bottom, so that no text moves** when it appears after a save: the writing stays put and only the scroller gets shorter. If the caret line was in view, it stays in view in the same frame. The scroll margins of `editor.md` are unchanged.
- It is part of the layout, not an overlay, so it covers no text. It does not take focus.
- In split mode it spans both halves of the note's pane. The conflict notice stays at the top; both can show.
- A note with no warnings has no bar, and the pane is as today.

Not the status strip: it belongs to the window, and FR-STR-01 asks for the warning on the note.

## Closed and open

**Closed** (default): the note's name, its type, and the first two warnings in short form, then `N more`. With one warning it shows that warning's full sentence. **The first warning's field is always named, at every width:** the second warning and then the type are dropped first, the note's name is cut with an ellipsis next, and the first short form wraps rather than being cut. When it wraps, the line is ordinary running text: the next line starts at the bar's edge, and `; N more` follows the last word. A name takes no more room than its own width, so a short name leaves no gap before the colon; a cut name keeps at least 4em.

**Nothing more to show, no button.** With one row and nothing unlisted, the closed bar already says the whole sentence, so there is no `Show all`. The command then focuses the bar, and the bar's accessible description is that sentence.

**A short window.** The bar, closed or open, is never taller than 40% of the pane. Where its content is taller, the bar itself scrolls (`overflow-y: auto`): nothing is cut off, and nothing is shortened to fit. It starts at the top for each note and each new set of words. In the open state the list still scrolls first.
- **The room of `(as last saved)` in a scrolling bar:** the height that the mark may not change is the content's (`scrollHeight`), not only the box's, so it never adds a line below the fold.
- **By keyboard:** while its content is taller than it, the bar is a tab stop (`tabindex="0"`, otherwise `-1`), with the focus ring. With focus on the bar, `↑` `↓`, `PageUp` `PageDown`, `Home` `End` and `Space` scroll it, as in any scrolling area; `Show type warnings` puts focus there when there is no button. In the open list `↑` `↓` still move between rows, each brought into view, and `PageUp` `PageDown` scroll through a row taller than the list. `Esc` works as below.

**Open** (`Show all`, then `Show fewer`): a heading `Alpha, a project note` and one row per warning. At most 8 rows high, or 40% of the pane if that is less; the list scrolls inside the bar.

**Every `more` counts warnings, never rows.** The closed bar's `N more` is `total` less the warnings its short forms stand for (a short form for five bad values stands for five). The open list's `and N more not listed` is `total` less the warnings received.

**Order:** the type's declared field order, as the index returns it. **Grouping:** one row per field and kind. Several bad items of a list, or several bad values of one key, share a row: `due has 5 values that are not dates: “soon”, “later”, “tbd” and 2 more.`

## Wording

The same function words these rows and the tooltips of `inline-fields.md`, so one fact is never said two ways.

| From the index | Sentence | Short form |
|---|---|---|
| `NotCoercible` | `due is not a date: “soon”. It is kept as text.` (`not a number`, `not true or false`) | `due is not a date` |
| `Missing` | `owner is required and missing.` | `owner is missing` |
| `NotInValues` | `status is “activ”. It can be active, waiting or done.` More than six: the first five, `or one of 7 others` | `status is not a listed value` |
| `NotInValues`, several of one field | `status has 2 values that are not listed: “a” and “b”. It can be active, waiting or done.` | `status is not a listed value` |
| `NotInValues`, the registry gives no list (a type left out for its size, or the request failed) | `status is “x”, which is not a listed value.` Several: `status has 2 values that are not listed: “a” and “b”.` and nothing after | `status is not a listed value` |
| `SeveralValues` | `status has 3 values, and project allows one.` | `status has 3 values` |
| `TypeCase` | `No type “Project”. Did you mean “project”?` | the same |

A value is cut at 40 characters. Field and type names are as written.

**Task-line fields are never reported** (ADR-0021 Amendment 1 §1). A required field written only on a task is therefore reported as missing, in the ordinary sentence: the answer does not say that a task has one.

A key that the type does not declare is not a warning (FR-STR-01). Its dotted underline says only that.

## With the underlines of `inline-fields.md`

- **One warning, two views.** The underline marks the span; the bar names it. The bar's count is the only count.
- **The bar states the saved note; the underline states the buffer.** While the buffer is dirty, the answer's hash is not the buffer's base hash, or the last request failed, the answer is marked `(as last saved)` in `text-secondary`. The next answer replaces it.
- **The mark takes no room from the warnings.** The buffer is dirty after every keystroke until the save, so a mark that needs room would drop a warning, or move the editor's edge, while the person types. The closed bar is laid out as though the mark were not there: the same short forms, the same cut of the name, the same number of lines and the same height, dirty or clean. The mark is then drawn only if it fits in the room left over, at the end of the bar, without changing any of those. Where it does not fit it is hidden from sight only: it stays in the bar's text for a screen reader, and the open list always shows it, under the rows. In a narrow pane the line of the button usually has the room.
- Properties have no underlines (`inline-fields.md`), so a warning about a property appears only here.
- The front end does not work out violations itself. A second set of rules could disagree with the index.

## A value that can't be read (#379; FR-STR-01, FR-STR-05, NFR-USE-01)

`unreadable { field, reason }` says that the value in the properties is no property: a part of it is missing or would be cut wrongly. A value that stands whole on its key's line and has no other meaning is read as text and gives no warning (architecture.md §4.5, *Ruling (task #379)*).

**The sentence** has four parts, in this order: the field, why, what follows, and what to write.

> `due` in the properties can't be read: *why*. Queries leave it out and the note is unchanged. *What to write.*

It says "in the properties" because an inline `due::` in the same note is still read. The short form is `due can't be read`, whatever the reason. The field is named as it is everywhere in the bar; the forms to type are set in `mono`, without quotation marks around them.

| `reason` | *why* | *What to write* (for a field `due`) |
|---|---|---|
| `syntax` | the line is written in a way Serat doesn't read | Write `due: value` on one line, with a space after the colon and no quotes around `due`. |
| `unquoted_link` | a link in a list has no quotes | Put each link in quotes: `- "[[Ann]]"` |
| `continued` | it goes on past its line, or a bracket is left open | Put the whole value on the `due:` line. For a list, leave nothing after the colon and put each item on its own line below. A bracket that is only text, as in `[0, 5)`, needs quotes around the value. |
| `block_text` | it is a block of text, marked `\|` or `>` | Put the text on the `due:` line. |
| `quote` | a quote never closes | Close the quote on the same line. |
| `nested` | it has a list or named values inside it, or uneven indentation | Write one value, or a list of plain items, all indented alike. An item that is only text, such as `a: b` or `[a]`, goes in quotes. |

The index gives the reason and no value, so the sentence quotes nothing from the note, and `due: value` is a pattern, not the note's text. The front end does not read the properties to make it more exact.

**`type` itself.** The note then has no type and is not checked, so this is the only row, the check is `undeclared`, and the bar has the note's name without a type. In place of "Queries leave it out and the note is unchanged.": "Until it can, the note has no type and is not checked. The note is unchanged."

**Order.** As for the others, the type's declared field order, as the index returns it: an unreadable value is not moved to the top. Within a field it comes first. It stands in place of `Missing`, and an inline value of the same field can add its own rows after it.

**Several.** One row and one count for each field, with no row that sums them. A field gives one reason, the first fault found, however many lines or items are wrong; another may show after that one is fixed and saved. The closed bar is as for any warnings: `Alpha, project: due can't be read; people can't be read; 1 more`. With one warning in all, it shows the full sentence, wrapped. In the open list, when two or more rows are unreadable, those rows leave out "Queries leave it out and the note is unchanged.", and one line under the list says it once: "Queries leave out values that can't be read. The note is unchanged."

**Which fields.** Those the type declares, and `type`. An unreadable key the type does not declare gives no warning.

## Go to (built second)

The bar is complete without it. In the second step each row gets a `Go to` button. Positions come from the buffer, by the scanner of `inline-fields.md` and the properties reader; the index answer carries none.

| Warning | Where `Go to` leads |
|---|---|
| A value | The first occurrence outside task lines with that key and literal (cut to 256 characters, as the answer's is), in properties or body; the value is selected |
| Several values | Each press, the next occurrence, wrapping |
| Missing, the key present with no value | After the colon |
| Missing, no key | The end of the last property line, or the start of a note without properties |
| `TypeCase` | The `type` line |
| `unreadable` | The key's line in the properties, after its colon |

It moves the caret and writes nothing. Where the field has gone from the buffer since the save, the caret does not move and `status is no longer there. It updates after the next save.` is announced.

## When it changes and disappears

| Event | The bar |
|---|---|
| Note opened | Asks, the first time only after the first paint; appears when the answer has warnings |
| Save indexed, `index://changed`, type note saved | Asks again; rows change in place (FR-STR-02: within a second) |
| Last warning fixed | Goes, with no success message |
| `check` is `updating` | Keeps the last rows with `Types are updating.`; with none, no bar |
| The answer is `null` (a new note, or online only) | No bar |
| Index not ready or rebuilding | No bar |
| Request fails | Keeps the last rows, `(as last saved)`; with none, no bar. Asks at the next event, and when the command is run with no bar |
| Another note in the pane | That note's answer only; a late answer for the old one is dropped |

No bar is not a claim that the note is valid.

**With nothing to show,** the command says the first of these that applies:

| When | The command says |
|---|---|
| The index is not ready | `This note hasn't been checked: the index is not ready.` |
| The last request failed, the first one or a later one | It asks again, once, and answers from what comes back: the bar, opened and focused as above, or one of the lines below. If that fails too: `Serat couldn't check this note. Run Show type warnings to try again.` |
| `check` is `updating` | `Types are updating.` |
| The answer is `null` (a new note) | `This note hasn't been checked yet.` |
| The answer is about another saved version (`indexed_hash` is not the buffer's base hash) | `This note hasn't been checked since its last change.` |
| `checked`, no warnings | `No type warnings.` |
| `undeclared` | `This note has no declared type.` |
| `type_note`, no problems | `This type note has no problems.` A type note is not checked against a type, so the line above for `checked` would claim too much |

With unsaved edits, the last three speak of the saved note and say so: `No type warnings (as last saved).`, `This note has no declared type (as last saved).`, `This type note has no problems (as last saved).` Here the mark is part of the sentence and is never left out.

`undeclared` can still carry one row, `TypeCase` or `unreadable` for `type`. The answer holds at most 200 warnings and 256 KiB of them, with the full count, so the list can be shorter than 200; whenever `total` is more than the warnings received, the open list ends with `and N more not listed`.

**No warning received, `total` above 0** (very long names, from a hostile or broken note). The bar reads `Alpha, project: 3 warnings, not listed because a name is very long.` (`1 warning, not listed because a name is very long.`) There is no `Show all` and no open list; a list already open closes, and focus stays on the bar. The sentence wraps, `(as last saved)` follows where it fits, and the live region says `Alpha: 3 warnings, not listed because a name is very long.`

Missing rows for an open note are never invented from the buffer: a new note gets its warnings after its first save. No action dismisses a warning: it goes when the note or the type is fixed.

## A type note's own problems

When `check` is `type_note`, the same bar lists its `problems`, in the words of `Reader::type_notes`, heading `project.md, a type note`, one row per problem in the core's words (`entry 2 refused: “x” is not a date`, `another type note with a lower path declares project`).

## Not in P2

`Add` for a missing field, rows on other notes about a type note's problems, `F8` stepping, `Hide` with a status strip count, and holding back a warning about a value still being typed.

## The command

`Show type warnings` changes no note. With a bar on screen it opens the list and focuses the first row, or focuses the bar where there is no button.

| In the note's place | The command |
|---|---|
| The note | As above; with nothing to show, it says why (*With nothing to show*, below) |
| The note, under the compare view | The same: the compare view lies over the editor only, and the bar stays in sight below it. The answer to the command is said, since the person asked for it |
| A viewer or the online-only pane, or no note | The bar is not shown. The command is greyed, with `Open a note first` |

## Keyboard

| Action | Binding |
|---|---|
| Open the bar and focus it | Command `Show type warnings` (`note.type-warnings`), no default chord; `Tab` from the editor also reaches its button, where there is one |
| Move between rows | `↑` `↓`; `Home` `End` |
| Go to the row's field (second step) | `↵` |
| Close the open list | `Esc` |
| Return to the editor | `Esc` when closed |

`Esc` in the editor is untouched, as for the conflict notice. After `Go to`, focus is in the editor.

## Accessibility

- A `region` labelled `Type warnings, Alpha`; with no button it is also described by its sentence, since focus lands on the region itself. Rows are a list; each `Go to` button's name includes the field (`Go to due`).
- A polite live region says, once when the set of warnings changes: `Alpha: due is not a date. owner is missing.` with at most three, then `and N more`. Silent on redraws and on returning to the note. **Under the compare view nothing is announced for the covered note** by itself; the answer to the command is still said.
- `Show all` carries `aria-expanded`.
- Both themes: `text-primary` on `accent-secondary-bg` is 14.35 and 8.79; `text-secondary` 6.76 and 5.32; focus ring 7.66 and 5.40. Meaning is in the words; the rule and fill only repeat it. Targets 24px. No motion.

## Responsive rules

Under 32em of pane width the closed bar is the note's name and the first short form, then `N more`, with the button on its own line; open rows put their button under the sentence.

## Performance (NFR-PRF-02)

Nothing runs on a keystroke. The first question to the index is asked after the first paint, so opening a note or a vault never waits for the bar. The request follows a save or an index change and is never awaited by typing. Finding positions happens on a press. The scenario `typed-note-fields-and-warnings` of `inline-fields.md` covers the bar appearing while typing.

## IPC data needed

In `contracts/ipc.rs` and architecture.md §5.6; the bar calls it.

`note_warnings(path) -> IndexRead<Option<NoteWarnings>>`, asked on opening a note, when the index becomes ready and on every `index://changed`, with one request in flight.

| Field | For |
|---|---|
| `indexed_hash` | `(as last saved)` |
| `type_name` | the heading |
| `check`: `undeclared`, `checked`, `updating`, `type_note { problems }` | which of the states above; only `checked` with no warnings means nothing was found (contracts/ipc.rs says what the check cannot see) |
| `warnings`, `total` | the rows and the count |

`values`, for the `NotInValues` sentence, comes from `type_registry` (`inline-fields.md`).
