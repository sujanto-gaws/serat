# Screen: Inline field assistance in the editor

Serves: FR-EDT-05, FR-STR-02, FR-STR-04, FR-STR-05, NFR-PRF-02, NFR-USE-01, NFR-USE-02, NFR-USE-03 · US-10, US-09
Design basis: ADR-0021 and Amendments 1 and 2, architecture.md §9.3, components.md §3, §9. Extends `editor.md`; where the two differ about inline fields, this file applies.

## The idea

A field is a line the writer also means as data. The key is the machine's word, set in mono; the value stays in the writer's own face. One thing changes when the note's type knows the key: the key turns from quiet to ink and bold, like a printed label that the form expects. Nothing else is decorated, and nothing moves when the mark arrives.

```
  status:: active                    declared: bold ink key
  statsu:: active                    not in the type: quiet key, dotted underline
  due:: next week                    declared date: value has a wavy underline
  We met [owner:: [[Ann]]] today.    bracketed: brackets stay visible, quiet
  - [ ] ship [due:: 2026-01-09]      task line: quiet key, never judged
```

## What is a field

Exactly the grammar of ADR-0021 Amendment 1 §2, the one the index uses:

- **Line form** `key:: value`: after indentation and at most one list marker with its checkbox. Any line of a paragraph, not only its first. The value runs to the first bracketed field on the line, or to the end, without a trailing ` ^id`.
- **Bracketed form** `[key:: value]` or `(key:: value)`, anywhere in a line. The closer is on the same line; brackets of the same kind must balance.
- A key is ASCII letters, digits, `_` and `-`, starting with a letter or `_`. A bare `key::` in mid-sentence is prose.
- **Never a field:** code spans, fenced and indented code, HTML blocks, inline HTML tags and comments, the properties block, a thematic break, a footnote definition, and anything that opens inside a link, image or wikilink.

One difference from the index, on purpose: a `key::` with an empty value is **marked as a key** as soon as `::` is typed, because the writer is filling it in. It gets no value judgement, and the index has no row for it.

## Appearance

Live preview and source mode use the same classes. Markers and brackets are never hidden, on a revealed line or off it (components.md §3).

| Part | Note's type declares the key | Type does not declare it | No judgement (below) |
|---|---|---|---|
| `key::` | mono, weight 600, `text-primary` | mono, weight 400, `text-secondary`, dotted underline in `text-secondary` | mono, weight 400, `text-secondary` |
| value | as the surrounding text | as the surrounding text | as the surrounding text |
| `[` `]` `(` `)` | `serat-marker` | `serat-marker` | `serat-marker` |

**A value that does not fit** a declared key: the value span gets a wavy underline in `accent-error`. The key stays bold. The text keeps its colour, so it reads as before. This covers a value that does not coerce to the declared kind (to `items` for a list, item by item) and a value outside `values`.

| Mark | Non-colour signal | Tooltip and accessible description |
|---|---|---|
| Declared key | weight 600 | none |
| Undeclared key | dotted underline | `statsu is not a field of project` |
| Not coercible | wavy underline | the `NotCoercible` sentence of `type-warnings.md` |
| Not in values | wavy underline | its `NotInValues` sentence |

The weight change does not reflow: JetBrains Mono has the same advance width at 400 and 600. Underlines take no room.

**No judgement** (quiet key, no underline) when: the note has no `type`; the name is not declared; the registry has not arrived or cannot be read; or the field is **on a task** (the innermost list item holding it is a checkbox item, its continuation lines included, and a checkbox inside a quote counts). A task's field belongs to the task, so the note's type says nothing about it (FR-STR-04). A field on a plain child bullet under a task belongs to the note and is judged.

**While the caret is inside a value**, or at its end, that value has no wavy underline. `2026-0` on the way to a date is not an error. It appears when the caret leaves, with no timer.

**The note's warnings.** `type-warnings.md` lists what is wrong with the note, the facts that have no span included (a missing required field, several values). The tooltips above use its sentences.

Contrast (both themes, `theme-matrix.md`): `text-primary` and `text-secondary` pass 4.5:1 on every editor ground including `selection`; `accent-error` as an underline is over 3:1 on `surface` and `surface-sunken` (6.08 and 4.94 light, 7.78 and 8.40 dark).

### In a drawn table or callout (FR-EDT-02, FR-STR-04, NFR-PRF-02)

**Not built, and it may come later:** it does not hold up #366. A key in a widget is readable as written, and `type-warnings.md` still lists every fault of the note.

A field that live preview draws inside a table or callout gets the **quiet look only**, whatever the type says: `key::` in mono, weight 400, `text-secondary`, and the brackets of a bracketed field as `serat-marker`. The value is as the text around it. No bold key, no underline, no `title`, no pointer and no hover: a dotted underline would read as a link there, and nothing here answers a click but as the rest of the widget does. The full marks appear when the caret brings the source back.

The look needs no type and no registry, so a widget is never drawn again because one arrived. It is found while the widget is drawn, by the grammar above, in the text that is drawn; nothing is done on a keystroke elsewhere. In a table cell only the bracketed form is a field.

### Two faults in the shipped editor that this work removes

1. Lezer reads `[due:: 2026-01-09]` as a link (checked against `@lezer/markdown` on 2026-12-31: `Paragraph(Link(LinkMark,LinkMark))`), so live preview hides the brackets and styles the text as a link. A bracketed field must not parse as a link. A real Markdown link or wikilink still does.
2. `SeratField` in `mdExtensions.ts` marks a key only at the start of a block and only before a space. It disagrees with the grammar above and is replaced by it.

The split preview pane and embeds are unchanged: they render the text as Markdown does.

## Which type the note has

The `type` key of the **buffer's** properties block, read by the front end the way the index reads it: a top-level key, the last one if repeated, a trailing comment dropped, matching quotes removed, compared exactly. So a type just typed applies before the note is saved. An inline `type::` does not bind. A note has **one type**: `type` is a scalar (ADR-0021 decision 2), and a list value names no type. If two type notes declare one name, the registry has already chosen.

The **declarations** are the saved and indexed type notes. A type note edited but not yet saved changes nothing; after its save they follow within a second (FR-STR-02).

A type that is being re-coerced (*types updating*) changes nothing here: the editor needs the declarations, not the stored rows.

## Completion of field names

The same popup as `[[` completion, with its own source. **Only names are offered.** No requirement asks for enumerated values in the editor (FR-EDT-05 and US-10 name field names), so none are offered; the enumeration shows in the tooltip of a value outside it.

**Body only.** Nothing is offered in the properties block: FR-EDT-05 is about inline fields and its criterion says "in the body".

### Where a name can go

1. **Line position:** after indentation and at most one list marker with its checkbox.
2. **Bracket position:** directly after `[` or `(` (not `[[`, not `\[`).

Never inside an excluded construct, a link or a wikilink. Elsewhere a word is prose and nothing is offered, also on `Ctrl` `Space`.

### When it opens

**By itself**, only when all of these hold:

- the note's type is declared;
- the caret is at a position above, after at least 2 key characters, with nothing after it on the line except blanks or the closer;
- those characters are a **case-sensitive** prefix of at least one offered name.

Case is the guard for prose: a sentence starts `Status`, a field is usually `status`.

**On request** (`Ctrl` `Space`, command `Show completions`): at any position above, with any prefix including none, matched without regard to case. Inside an existing name it replaces the whole name before `::`.

After `Esc` the popup does not reopen by itself for the same word.

### What it lists

- The type's fields **in declared order** (ADR-0021: list order is the order of completion), filtered by prefix. No re-ranking, no fuzzy match.
- A name that cannot be an inline key (`échéance`) is left out: written in the body it would be prose.
- Each row: the name (mono) and a detail in `text-secondary`: the kind (`text`, `number`, `date`, `true/false`, `list of date`), then `required` if so. Marking a name the note already has needs a scan of the whole note and is **not in the first build**.
- The list has one heading, `project fields`, so the writer sees which type is speaking.
- **On a task line**, the type's fields are listed as elsewhere, with the detail `goes to the task` instead of `required`. `due`, `owner` and `est`, the three a task query reads, are added after them when the type does not declare them.

### What it inserts

| Position | Result (`‸` is the caret) |
|---|---|
| Line | `status:: ‸` |
| Bracket, closer present | `[status:: ‸]` |
| Bracket, no closer on the line | `[status:: ‸]`, the matching closer added |
| `::` already there | the name only is replaced |

No default value is inserted (ADR-0021: `default` is used only when Serat creates the field from a view or template).

### Keys

A popup is **self-opened** when typing opened it, at a line or a bracket position, and **requested** when `Ctrl` `Space` or the command opened it, or was pressed while it was open. It stays requested until it closes.

| Key | Self-opened field popup | Requested field popup |
|---|---|---|
| `Tab` | Insert the selected name | The same |
| `Enter` | Close, and make a new line | Insert the selected name |
| `↑` `↓` `PageUp` `PageDown` | Close, and move the caret as usual | Move in the list |
| `Ctrl` `Space` | Becomes requested | No change |
| `Esc` | Close | Close |

**The rule: nothing is inserted that was not asked for.** A self-opened popup takes neither `Enter` nor the arrows, so `(status` then `Enter` stays `(status` and a new line, and pressing `↓` to reach the next line never leaves the next `Enter` armed. To choose another row, ask with `Ctrl` `Space` or type more of the name.

On the row that inserts nothing (below), `Enter` and `Tab` close the popup and then do what they normally do.

`Tab` is a new command, `Accept completion` (`editor.completion-accept`), registered with `preventDefault: false`. It declines, so the key stays native and `Tab` leaves the editor, **only when no popup is open or the inert row is showing**. With any other popup open it consumes the key, also in the first 75 ms, when CodeMirror's `acceptCompletion` still declines; nothing is inserted then, and the next `Tab` accepts. A test asserts both.

A highlighted row suggests `Enter`, so in a self-opened popup the selected row carries a `Tab` keybinding chip (components.md §5) at its right end, and its accessible name ends `Tab to insert`. A requested popup has no chip. The command is one for the whole popup, so `Tab` will also accept in the `[[` popup, whose other keys are unchanged.

A pointer click on a row inserts it. Moving the caret away, blur, `⌘` `O` and `⌘` `K` close the popup. It does not open during IME composition.

### Coexistence with `[[`

One `autocompletion()` instance holds both sources. Inside an open `[[` the wikilink source answers and the field source returns nothing, also inside a field's value (`[owner:: [[An`). The field source answers only at a name position. The overlay switcher is a different surface and is untouched.

### When there is nothing to offer

The popup never opens by itself in these cases. On `Ctrl` `Space` at a name position it shows one row that inserts nothing:

| Case | Row |
|---|---|
| No `type` | `No type. Add type: to the properties to get field names.` |
| Type not declared | `No type note declares “projct”.` With a declared name differing only in case: `No type “Project”. Did you mean “project”?` |
| Type declares no usable field | `project declares no fields for the body.` |
| Prefix matches none | `No field of project starts with “x”.` |
| Registry still loading | `Reading types…`, replaced by the list when it arrives |
| Index not ready or unreadable | `Field names appear when the index is ready.` |

## Nothing blocks a keystroke (NFR-PRF-02)

| Work | When | May be late? | What shows meanwhile |
|---|---|---|---|
| Finding fields and excluded ranges, marking keys | With the edit, over the **visible lines only** | No | n/a |
| Reading the note's `type` | When an edit touches the properties block | No | n/a |
| Value checks | With the decoration pass | No | n/a |
| Registry fetch | Vault open, index ready, `index://changed` | Yes, never awaited by typing | Quiet keys, no underlines; the marks appear in place |
| Completion list | CodeMirror's async source; typing supersedes it | Yes | The popup appears after the last keystroke, or not at all |
| Syntax tree behind the viewport | CodeMirror's time-sliced parser | Yes | No marks on lines the tree has not reached; they appear with it |

No IPC on any keystroke. A line longer than 5,000 characters is not scanned for marks (it is shown as plain text; the index still reads it).

**Measured by** the NFR-PRF-02 scenario `typed-note-fields-and-warnings`: keystrokes into a typed 5,000-line note dense with field marks, while the field popup opens and the warnings bar of `type-warnings.md` appears.

## Accessibility

- The popup is CodeMirror's `listbox`, with its own announcement of the selected row; the detail is part of the option's name.
- A marked key or value carries its tooltip text as `title`. A tooltip never appears for the keyboard, so the palette command `Describe field at cursor` (`editor.describe-field`, no default chord) says the same text in the editor's polite live region, for example `due, date, from project. “next week” is not a date.`
- Marks never rely on colour: weight, dotted, wavy.
- Both themes use roles only; forced colours keep underline styles and weight.
- No motion.

## IPC data needed

In `contracts/ipc.rs` and architecture.md §5.6; the command is built, and the editor calls it (#366). A type left out of a `truncated` answer is treated as undeclared.

| Need | Shape | Refresh |
|---|---|---|
| Active declarations | `type_registry() -> IndexRead<TypeRegistry>`: each type's `name`, and its `fields` in order with `name`, `kind`, `list`, `required`, `values`, `default` | Vault open, index becoming ready, every `index://changed`; redraw only if the answer differs |

**The types belong to one vault.** After a vault switch they are *loading* until the new vault has answered: nothing is marked or offered from the old vault's types, and an answer that arrives late for the old vault is dropped. Meanwhile keys are quiet and the field popup reads `Reading types…`, as at a first open.

The note's own type needs no command: it is read from the buffer. Value checks repeat `serat_core::coerce` (`number`, `date`, `boolean`) in TypeScript, on the value with its matching quotes removed (`due:: "2026-01-09"` fits a date). One shared fixture is run by both sides so they cannot drift. It covers literals and their verdicts, and field positions: every row of the tables of ADR-0021 Amendment 1 §1 (whose field it is) and §2 (the grammar).

## Responsive rules

The popup is at most `min(32em, 90vw)` wide and 8 rows high; the detail is cut with an ellipsis before the name is. Marks are inline text and wrap with their line at every width, both modes.
