# Screen: Query block, the rendered `sq` fence

Serves: FR-VIW-01, FR-VIW-02, FR-VIW-03, FR-VIW-04, FR-STR-06, FR-STR-07, FR-STR-08, FR-STR-09, FR-STR-10, NFR-USE-02, NFR-USE-03, NFR-PRF-02, NFR-PRF-05 · US-11, US-12, US-13, US-28
Design basis: ADR-0022 Amendment 1 (estimate shown with `expensive`), ADR-0021 Amendment 1 §4 (types updating), `grammar/lowering.md` §3, §4, §6 and §8, `contracts/ipc.rs` `QueryAnswer` and `IpcError` (task #285), constraints C-03 and C-04, components.md §8. Copy: `index-state-copy.md`, section *Query blocks*. Built so far: task #288. This spec is written as a diff from it; the list at the end is the work of #291.

P2 requires the table (FR-VIW-01) and the embedded block (FR-STR-10). Board, calendar, list and gallery are P3 in the PRD (FR-VIW-02 to FR-VIW-04); their rules are set here so that each is built once.

## The idea

A query block is a page of the note that was copied out of other notes. It reads as part of the writing: no card around it, no toolbar, no title of its own. Rows are ruled horizontally, like the strips of a lontar bundle, and indigo appears only where something can be opened. The block speaks only when it has something to say: a warning, a cut, a refusal.

The webview displays what the answer holds (C-03). It never builds, rewrites or evaluates a query. Reordering rows that are already on screen is display, and it never touches the file (C-04).

## Layout

```
┌ warning band (only when there are warnings) ─────────────┐
│ This query is costly: about 710,000 index lookups. …     │
└──────────────────────────────────────────────────────────┘
  title              due            budget   done
  ────────────────────────────────────────────────────────   border-strong
  Alpha              2026-03-04     12000     ✓
  ────────────────────────────────────────────────────────   hairline
  Beta                                        ✗
  ────────────────────────────────────────────────────────
  Showing the first 500 of at least 501 rows. …
```

Order from the top: refusal, warnings, the view, the truncation line. Text is `--serat-font-ui` at `--serat-type-ui-size`; group labels and column headers use `--serat-type-ui-medium-weight`. The block has vertical padding `--serat-space-2` and no margin (CodeMirror does not measure a margin on a block widget). Its width is the editor measure.

## States

| State | Trigger | Body | Warnings |
|---|---|---|---|
| Loading | No cached answer | One line, `Running query…`, `text-secondary`. No spinner and no skeleton | None |
| Result | `QueryAnswer` with rows | The view named by `view.kind` | Band above the view |
| Empty | `QueryAnswer` with no rows | `No rows match this query.` in `text-secondary`; no header row, grid or columns | Band above; an unresolved link is the usual reason |
| Truncated | `truncated` | The view, then the truncation line below it | As Result |
| Stale | `types_updating` with a cached answer | The refusal line, then the kept rows | Those of the kept answer |
| Types updating | `types_updating`, nothing cached | The refusal line only | None |
| Too expensive | `expensive` error | Refusal with the estimate; no rows | None |
| Compile error | `sq_compile` | Error body (below); no rows | None |
| Index unavailable | `index_unavailable` | One refusal line per index state | None |
| Failed | Any other rejection | `The query could not be run.` | None |

A re-run keeps the old rows on screen until the new answer arrives, and an identical answer redraws nothing. An answer of more than 50 cells (rows times columns) shows its header and reserved room at once, and its rows are appended in chunks, each after a painted frame (NFR-PRF-02, task #309). Over a result already shown, the new one is built out of sight and replaces it when whole; an answer that arrives meanwhile is drawn after it. The contract caps a result at 500 rows and returns it in one piece, so architecture §9.1's "first page immediately" is met by drawing those rows in chunks off the update cycle; nothing streams from the engine. A long table draws only its window (*Long tables*, task #319), so the chunked draw fills the window and no more.

**Warning band.** One line per warning: `accent-secondary-bg` fill, 3px left rule in `accent-secondary`, `text-primary`. It sits above the view, because a note under 500 rows is not seen.

**Refusal.** The same shape in `accent-error-bg` and `accent-error`. The words carry the meaning; the colour repeats it.

**Compile error.** The widget stands in place of the source, so the error quotes the source back:

```
  This query has an error, so nothing ran.
  unknown field `ownr` on type project
  Line 2, column 8
    select ownr, due
           ~~~~
  [ Edit query ]
```

- The excerpt is the whole line of the block's text that holds `span.start`, in `--serat-font-mono` on `surface-sunken`, with the span underlined wavy in `accent-error`. Slice by `span` (UTF-16 units), never by `byte_start` and `byte_end`. An empty span at the end of the input underlines one following blank. A span that runs past the line is underlined to the line's end. The excerpt scrolls sideways; it does not wrap.
- Line and column are 1-based and counted within the block, not the note.
- Several diagnostics each get message, position and excerpt. The heading then reads `This query has N errors, so nothing ran.`
- `Edit query` places the caret at the first span's start, which reveals the source with the marks #288 draws.

## Cells

Shared by every view kind. Values are text nodes, never markup.

| Value | Shown as | Alignment |
|---|---|---|
| Text | As written; wraps, except in a long table | Left |
| Number (kind `num`, or a numeric string under `any`, below) | As written, no digit grouping (a year must not read `2,026`), tabular figures | Right |
| Date | As written, in `<time>`; a time keeps its `T` | Left |
| Bool | A glyph pair: check mark `✓` (U+2713) for true, ballot cross `✗` (U+2717) for false, both `text-primary`, each with hidden text `true` or `false`. Not a checkbox: nothing here can be ticked | Left |
| Link (`[[…]]` in any kind) | A wikilink as components.md §3 draws it, showing the label or target; unresolved links are rust with a dotted underline | Left |
| List | Items joined with `, `, each by its own rule | Left |
| Missing (`null`) | Blank. Never `false`, `0` or a dash (FR-STR-10) | |
| Did not coerce (`value` null, `anchor.raw` present) | The raw text in `text-secondary` with a dotted underline, and `title` and hidden text `not a number`, `not a date` or `not true or false` | By column kind |

**Numbers under `any`.** An undeclared field arrives as a string (`grammar/conformance.md`, `undeclared-field`). It counts as a number, for alignment and for sorting, only if the whole string is a finite decimal as `number` in `crates/serat-core/src/coerce.rs` accepts it: it matches `^[+-]?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?$` and its value is finite. Never bare `Number()`, which takes an empty string and `0x10`. A quoted value that the index holds as text is indistinguishable here and is read as a number.

Unresolved links are found with the `resolve_links` resolver live preview already uses: the link values of a draw are de-duplicated and sent in batches of at most 1,000 targets, the most one call answers. Cells are read-only in this spec; editing a table cell (FR-VIW-05) is `screens/table-cell-edit.md`, which also changes what a click on a data cell does once it is built.

**The link to the row's note.** The naming column is the first selected column named `title`, `text`, `file.name` or `file.path`. Its value is the link to the row's note, or the file name if the value is missing. When no such column is selected, or its value is itself a wikilink, the row gets a leading column of its own holding the file name as the link, with the hidden header `Note`. A status or a date is never made into the note link. Rows of a folded query (`source` null) have no link. A task row's link opens the note.

## View kinds

### Table

- Header row of column names as given; names are not unique, so sorting is by column position.
- No vertical rules and no zebra. A `border-strong` rule under the header, `border-hairline` under each row, cell padding `--serat-space-1` by `--serat-space-2`.
- A view `group by` gives one `tbody` per group, headed by a row-group header `open (2)`.

**Sorting (FR-VIW-01).** Each header is a button. Activating it cycles ascending, descending, then the query's own order. One column sorts at a time, rows move only within their group, and ties keep the query's order. Missing and uncoerced values are last in both directions.

| Column kind | Order | Header when sorted |
|---|---|---|
| `date` | By the written text, so a bare day comes before a time on that day | `aria-sort`, a caret glyph |
| `num` | Numeric | The same |
| `text` | Case ignored for ASCII letters, as SQ sorts | The same |
| `bool` | false, then true | The same |
| `any` | Numbers first (the parse rule under *Cells*), then text | The same |
| `list` | Not sortable: plain header, no button | None |
| Link values (no kind of their own) | By the label shown | As their column |

The caret is a CSS chevron in `currentColor`, up for ascending and down for descending, `aria-hidden`; unsorted headers show none at rest and a `text-tertiary` chevron on hover or focus. The sort is held in memory for the block (note path and block text), survives the caret entering and leaving, and is never written. When the result is truncated, the truncation line also says that only the rows shown are sorted.

#### Long tables (task #319)

A table of more than 30 lines (rows and group headings together) is **windowed**: only the lines in view, six beyond each edge and the line that holds the keyboard are in the DOM, and empty spacer rows hold the room of the others. A table of 30 lines or fewer is as above. The list, board, calendar and gallery are unchanged.

- The table has its own scroll box, 24 UI lines high (`calc(var(--serat-type-ui-line) * 24)`), scrolling both ways. The block's height does not change as rows are drawn, so nothing below it moves. The header stays at the top of the box, on `surface`, over a `border-strong` rule.
- Cells do not wrap, and are cut with an ellipsis at 32em (*Windowed tables* gives the ruling and how the whole text is read), so every line is one row high. The height is measured once, from the first row drawn. A column is as wide as its longest text among all the rows, up to the cut, so it does not change width while scrolling (longest by character count, so a column of wide letters can still grow).
- A line under the box says `500 rows`, unless the result is truncated.
- Sorting orders all the rows, not the drawn ones. The box keeps its scroll position through a sort, a re-run and the caret passing through the block; none of this is written.
- The arrows, `Home`, `End` and `⌘` with them move over all the rows; a move to a row out of view scrolls the box to it. The row holding the tab stop stays in the DOM when the reader scrolls away, so the focus is not lost, and the next key brings it back into view.
- A press on the box's scrollbar does not reveal the source.
- Only drawn rows can be selected with the mouse or found by the webview's find.

### List

`ul`, one item per row: the naming value, then each other non-blank column as `name: value` with the name in `text-secondary`. A view `group by` gives a labelled list per group. No columns selected besides the name gives a plain list of links.

### Board

- One column per group value, in the order of first appearance; the engine sorts by the key with missing last, so `No value` is the last column.
- Column header: the group value and the count, `doing (4)`. A link value shows its label.
- Each row is a list item inside its column, with the content of a list item.
- Columns are 16em wide on `surface-raised` with a hairline and `radius.md`; the board scrolls sideways.
- **Empty groups.** There are none: the answer carries only values that rows have. FR-VIW-02's column per declared enum value (P3) needs the values in the contract and is not met by this spec.

### Calendar

- A month grid, Monday first, caption `March 2026`. A row is placed by the first ten characters of `date`, so a date with a time (`2026-03-04T09:00`) lands on its day.
- Today carries a 2px `accent-interactive` rule above its number and `aria-current="date"`.
- The first month shown is the current month, or the next month with rows, else the last. The buttons `Earlier` and `Later` move between months that have rows, and are `aria-disabled` at the ends.
- **Overflow.** A day shows 3 rows, then a button `+4 more` that shows the rest in place and becomes `Show fewer`. The week grows; there is no popover.
- **Undated rows** are listed under the grid with the line `3 rows without a date`. If no row has a date, only that list is shown.

### Gallery

- A grid of cards, `repeat(auto-fill, minmax(12em, 1fr))`, gap `--serat-space-3`. A card is a hairline box with `radius.md`: a 4:3 cover, then the list-item content.
- **The cover image** is the first cell, in column order, holding a link that resolves to an image asset (the first such item of a list cell). If there is none and the row's own `source.path` is an image, that is the cover.
- **Fallback:** the row's note title (the naming value) set large in `--serat-font-prose` on `surface-sunken`. Used when no cover is found, when the image fails to load, and for online-only files. Drawing a gallery must never download one. That depends on the asset scheme answering 404 for a file that is not local (ADR-0018 item 9, brief B, task #274); the block has no check of its own, so image covers ship only once that has landed.
- Images are a plain `<img>` through `assetUrl` (components.md §4), `loading="lazy"`, `object-fit: contain` so that a page or diagram is not cropped, `alt` empty because the title follows.
- A view `group by` puts a group heading above each group's grid.

## Responsive rules

The block follows its own width (a CSS container query), not the window, because a split pane narrows it.

| Block width | Table | List | Board | Calendar | Gallery |
|---|---|---|---|---|---|
| 32em and over | Sideways scroll if wider than the block | Wraps | Sideways scroll | 7-column grid | Auto-fill grid |
| Under 32em | The same; no column is hidden | Wraps | Columns stack, full width | Agenda: only days with rows, each a dated heading and its list | One column |

## Keyboard map

The result is one Tab stop (two or three with calendar buttons), so a long table never traps Tab.

| Action | Binding |
|---|---|
| Move from the editor into the result at or after the caret; from a result, put the caret in its source | `⌘` `⇧` `↵` (command `Focus query result`, `query.focus`). `Ctrl` `Shift` `Enter` on Windows and Linux |
| Move between cells (table), days (calendar), cards (board, gallery), items (list) | `↑` `↓` `←` `→` |
| First or last cell in the row; first or last cell of the result | `Home` `End`; `⌘` `Home`, `⌘` `End` |
| Open the link in the focused cell or card | `↵` |
| Cell with several links | `↵` focuses the first, `←` `→` move among them, `Esc` returns to the cell |
| Sort by the focused header | `↵` or `Space` |
| Leave the result for the editor | `Esc` |

Arrow keys stop at the edges. In a board, `←` `→` change column and `↑` `↓` change card. Keys pressed inside the result belong to it, not to CodeMirror. A click on a link or button acts; a click anywhere else places the caret and reveals the source. After a redraw, focus returns to the same row and column, or the nearest that exists. In a long table the arrows count every row, drawn or not.

## Accessibility

- The block is `role="group"` with `aria-label="Query result"`.
- A table is a native `table` with `role="grid"`, `th scope="col"` and `scope="rowgroup"`, `aria-sort` on the sorted header, and a roving `tabindex`. The calendar is the same with full dates as cell labels. Lists, boards and galleries are lists; each board column is a `section` labelled with its value and count.
- A long table says its full size: `aria-rowcount` on the table (rows and group headings, plus the header) and `aria-rowindex` on every row in the DOM, so a screen reader announces "row 57 of 501" though about 30 rows are there. Spacer rows and the column-width row are `aria-hidden`. Each group's `tbody` carries its heading and count as `aria-label`, for when the heading row is not drawn. A screen reader's browse mode reaches only the rows drawn; the arrows of the grid reach them all. Scrolling says nothing, and the live region says the same line as for a short table (`Query result: 500 rows.`).
- **One polite, atomic live region per block**, present before its content. It says the result line and then every warning: `Query result: first 500 rows. This query is costly: …`. For a refusal it says the refusal. A compile error says the heading and the first message. It speaks only when its text differs from what it last said for this block, so re-runs and the caret passing through are silent. Sorting says `Sorted by due, ascending.`
- Focus is a 2px `border-focus` outline with `--serat-focus-ring-offset`. Link and Bool states never rest on colour alone. No motion.

## Tokens

Only `--serat-*` custom properties; no literal colour, in the stylesheet or in script. Used: `text-primary`, `text-secondary`, `text-tertiary`, `text-link`, `unresolved-link`, `surface-raised`, `surface-sunken`, `border-hairline`, `border-strong`, `border-input`, `border-focus`, `accent-interactive`, `accent-secondary`, `accent-secondary-bg`, `accent-error`, `accent-error-bg`, the `space`, `radius`, `font` and `type-ui` families.

An `sq` fence inside a callout is drawn as a query block in the callout's box (task #308); it must be closed inside the callout, a fence in a quote nested in the callout stays text, and a collapsed callout runs its queries when first expanded. A `#^id` link target scrolls the block that carries the id into view (the block before, when `^id` is on a line of its own) and puts the caret on the id's line, as a `#heading` target does (an id counts where the indexer counts it, `strip_block_ref`, ADR-0021: at the end of a paragraph, table, list item or whole quote, never in code); a long table is scrolled to as a block, not to a row.

## What #291 ratifies and changes in #288

1. **Ratified:** fence detection (closed, non-empty `sq` fences), rendered outside the selection and raw inside it, and the diagnostic marks in the source.
2. **Ratified:** `QueryRunner` as built: 200ms settle, cache per path and text, re-run on `index://changed` and on ready, rows kept only through `types_updating`.
3. **Ratified:** `Running query…`, the deferred draw of a large answer (measured by #290, chunked by #309), no redraw of an identical state, text nodes only, `Esc` back to the editor.
4. **Ratified:** blank for missing values, dates in `<time>`, numbers right-aligned, list joining, group labels with counts, `No value`.
5. **Changed:** warnings move above the view; the truncation line stays below.
6. **Changed:** warning, refusal, empty and truncation wording, per `index-state-copy.md`; estimates are rounded to two significant figures; unresolved targets gain `[[ ]]` and stop at three.
7. **Changed:** `index_unavailable` uses its own line per state, with no progress count and never `index: ready`.
8. **Changed:** compile errors show the heading, position, quoted line and `Edit query`.
9. **Changed:** Bool cells show `✓` or `✗` instead of `true` or `false`.
10. **Changed:** uncoerced values show their raw text instead of a blank.
11. **Changed:** link cells show unresolved styling.
12. **Changed:** a note-link column is added when no naming column is selected or it holds a wikilink; the fallback to the first column goes.
13. **Changed:** table headers sort; the vertical cell borders go.
14. **Changed (bug):** the calendar accepts dates with a time; today they fall into the undated list. Test with `2026-03-04T09:00`.
15. **Changed:** the calendar gains today, the 3-row day limit and the narrow agenda; its buttons are renamed `Earlier` and `Later`.
16. **Changed:** gallery is drawn; the table fallback and its note go.
17. **Changed:** cells, cards and items take roving focus, with `query.focus`; `ignoreEvent` covers their key events.
18. **Changed:** the announcement, which already says the expensive and unresolved-link warnings, also says compiler warnings, and is skipped when unchanged.
19. **Changed:** the board stacks below 32em.
20. **Ratified:** the calendar month is kept across re-runs. **Changed:** it is also kept when the caret enters and leaves the block, held with the sort.
21. **Ratified:** wikilinks in a result are resolved and opened relative to the note that holds the query.
22. **Changed:** group labels go from weight 600 to `--serat-type-ui-medium-weight` (500).

## Windowed tables

Rulings of task #326 on the windowed table of task #319 (a table of more than 30 lines, rows and group headings together). Serves FR-STR-10, US-13, NFR-USE-01, NFR-PRF-02. Shorter tables are unchanged and their cells wrap.

1. **Cells do not wrap, and are cut with an ellipsis at 32em.** One line per row makes the window arithmetic exact, and the cap stops one long value from pushing every other column out of sight; the column-width row obeys the same cap. A cut cell, and only a cut cell, has a `title` with its whole text for the pointer. On keyboard focus the same text shows, wrapped, in a box under the cell, because a `title` never appears for the keyboard and Serat has no line that speaks for a cell. The box follows components.md §5 (`surface-overlay`, `elevation-overlay`, `border-hairline`), is not clipped by the scroll box, moves no layout, is `aria-hidden` (the cell already holds the whole text for a screen reader), and shows at most 12 UI lines; the rest is read in the note. It closes when focus leaves, on scroll, or on `Esc`, and the next `Esc` leaves the result.
2. **The box is 24 UI lines high, `calc(var(--serat-type-ui-line) * 24)`, about 15 rows.** That is enough to compare rows and leaves the note around it in sight on a laptop screen; the height is fixed, so nothing below the block moves.
3. **A line under the box says how many rows there are: `500 rows`, in `text-secondary`.** Overlay scrollbars are invisible at rest and the box can end exactly between two rows, so neither shows that there is more. A truncated result has no such line, because the truncation line already gives the number. No fade, which would dim a row that is there to be read, and no `rows 1–15 of 500`, which would change on every scroll. It is not part of the live region, which already says the count.
4. **Find-in-page and screen-reader browse mode reach only the rows drawn; this is accepted as the price of a window (NFR-PRF-02).** The full size is stated (`aria-rowcount`, `aria-rowindex`, and the count under the box), and the grid's arrows, `Home`, `End` and `⌘` with them reach every row. There is no other complete view of a result in the app; vault search finds the text in the notes it came from, but does not reproduce the table.
