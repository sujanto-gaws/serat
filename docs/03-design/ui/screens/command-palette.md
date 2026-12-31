# Screen: Command palette — every action, its binding, rebindable

Serves: FR-NAV-06, NFR-USE-01
Design basis: architecture.md §9.3 "The command registry"

## Layout

Same overlay chrome as the quick switcher (components.md §5); opened with `⌘` `K`. The palette is a view onto the single command registry every keybinding in the app is built from — this spec is also, functionally, the UI for NFR-USE-01's "Inspect" acceptance method: what a reviewer looks at to confirm every primary action is listed and bindable.

```
┌──────────────────────────────────────────┐
│  toggle liv█                              │
├──────────────────────────────────────────┤
│  Toggle live preview          ⌘ ⇧ M        │
│  Toggle context pane          ⌘ .          │
├──────────────────────────────────────────┤
│  ↑↓ navigate   ↵ run   esc                │
└──────────────────────────────────────────┘
```

## Content

- Fuzzy-matched over every registered command's name (not id — ids are internal, e.g. `editor.togglePreview`; names are what's shown, e.g. "Toggle live preview," per the writing guidance: name things by what users understand).
- Each row: command name (`ui`, matched characters bolded in `accent-interactive`) left-aligned; its **effective** keybinding chip-pair right-aligned (components.md §5's keybinding chip) — effective meaning the user's rebinding if one exists, the registry default otherwise. A command with no binding at all (some exist only for palette/API access) shows no chip, not an empty chip.
- Commands unavailable in the current context (`when` clause false — e.g. "Insert link to selected file" with no tree selection) still appear, greyed (`text-tertiary`, exempt from contrast as disabled; the selected one is `text-secondary` in both themes, so its reason stays readable), so the palette stays a complete map of the app rather than a moving target; selecting one shows why it's unavailable instead of silently failing.
- **Matched letters in a greyed row** (#427; NFR-USE-01, FR-NAV-06) take the row's own grey, selected or not, and stay bold. The weight shows what matched; `accent-interactive` is kept for commands that can run, or `Undo` typed in full looks available. It applies to every unavailable command. The chips do not change. Contrast on the palette's ground, light and dark: a greyed row 3.25 and 6.32 (`text-tertiary`, exempt as disabled), the selected greyed row 6.83 and 6.09 (`text-secondary` on `bg-selected`). *Not built:* `.overlay-row.unavailable .hit` in `app/src/overlays/overlay.css` still takes the accent.
- Grouping: none by category in the default view — a single ranked list keeps the fuzzy-match behaviour predictable. Typing `>` is reserved for a future category filter (not built in P1; noted so the affordance isn't accidentally claimed by another feature).

## Rebinding shortcuts (NFR-USE-01)

Rebinding does not happen inside the palette itself (the palette is for *running* commands quickly, not configuring them — conflating the two would slow down the common case for the rare one). Instead:
- Each palette row has a secondary affordance, a small "Rebind" icon button that appears on row hover/focus, opening a **compact inline editor** in place of that row: "Press new shortcut…" with a live-captured chip preview, `Enter` to confirm, `Esc` to cancel, `Backspace` to clear the binding entirely (falls back to none, not to the default — an explicit "no binding" is a state distinct from "I never touched this").
- The same rebinding surface is also reachable as a full **Settings → Keybindings** table (not specified further here — it is the same registry rendered as a two-column table, `command` / `binding`, sortable, filterable, out of scope for a modal-vs-page decision this doc doesn't need to make since it's not one of the nine listed screens) for someone who wants to review or export the whole map.
- **Conflict handling**: attempting to bind a chord already in use *in the same `when` context* shows an inline warning naming the colliding command, with two choices — `Reassign` (the new command takes it, the old command loses its binding, both are recorded) or `Cancel`. This mirrors the registry's own unit-test invariant (architecture.md §9.3: "no two commands share a binding in the same `when` context") back to the user instead of silently allowing a conflict the registry would later fail on.
- Rebindings persist to the settings TOML (`[keybindings]`, keyed by command id, per FR-PLT-05) — nothing here is index-derived or vault-derived, so it survives a rebuild and does not sync with the vault's own files.

## States

| State | Presentation |
|---|---|
| Default (opened, empty query) | All commands, ranked by frecency of use (same signal family as the switcher, stored per-command rather than per-note) then alphabetically for ties. |
| Typing | Fuzzy filter as above. |
| No match | "No command matches “xyz”" — no secondary action here (unlike the switcher, there's nothing to "create"). |
| Rebinding in progress | Inline capture row, described above; rest of the list dims slightly (`opacity: 0.5`) to focus attention without a modal. |
| Conflict on rebind | Inline warning row beneath the capture row, `accent-error-bg` background, `Reassign` / `Cancel` buttons. |
| Command unavailable in context | Greyed row, still selectable, shows a one-line reason instead of running ("Select a file in the tree first"). |

## While something covers the note (#422; NFR-USE-01, NFR-REL-01, FR-VLT-05)

The note is covered when the editor column shows something else in its place: the online-only pane, a viewer or the compare view (components.md, *Where the document is*). The palette, the switcher and a side pane's flyover do not cover it. No command changes a note that is not on screen.

| Command | While the note is covered |
|---|---|
| Every command that acts in the editor: undo, redo, the line commands, comment, newline, the cursor and selection commands, completion, follow link, callout fold, focus query result | Greyed, with the reason |
| `Insert link to selected file` (`tree.insertLink`) | Greyed, with the reason |
| `Save now` | Available: it writes what is already typed and changes no text |
| `Toggle live preview / split`, `Focus editor pane` and every command that is not the editor's | As without a cover |

| Cover | Reason in the palette | On the status strip, for `Insert link` from the tree |
|---|---|---|
| Compare view | `Close the compare view first` | `Close the compare view to insert a link.` |
| Viewer or online-only pane | `Open a note first` | `Open a note first to insert a link.` |

- **Greyed, not left out,** as for any command unavailable in context (*Content* above).
- **The view is never closed for a command.** An undo that first closed the comparison would change the note before the reader had seen which note or what text it acts on.
- **`Insert link` from the tree,** by its chord or its context menu, inserts nothing and opens or closes nothing. Focus stays in the tree. The menu item is greyed with the palette's reason, and the chord puts the line above on the status strip.
- **Where the check belongs.** One answer to "is the note covered", asked by the palette and by `Insert link`, not a test in each command, so a command added later is covered too.

**Built** (#427) for the palette and `Insert link`. Still open (#422): with the compare view up, `Tab` or `Shift+Tab` reaches the note behind it, where its keys act and typing changes it.

## Keyboard map

| Action | Binding |
|---|---|
| Open palette | `⌘` `K` |
| Move selection | `↑` `↓` |
| Run selected command | `↵` |
| Start rebinding the selected command | `⌘` `R` while a row is focused (mouse users get the hover icon) |
| Confirm captured shortcut | `↵` (auto-confirms on any valid non-modifier-only chord after a short settle, so the user doesn't have to remember to press Enter after pressing the shortcut itself — pressing the intended chord *is* the input) |
| Cancel rebinding | `Esc` |
| Dismiss palette | `Esc` |

This table is a subset of the single authoritative binding set in `components.md` §7.

## Responsive rules

Same as the quick switcher (components.md §5, `quick-switcher.md`): 560px card, `min(560px, 90vw)`, ≥ 6 visible rows above 480px window height.

## Accessibility

- Same listbox pattern as the switcher. The keybinding chip-pair for each command is included in the row's accessible name as spoken text ("Toggle live preview, Command, Shift, M") rather than relying on visual glyph chips alone.
- The inline rebinding capture announces via a live region what chord was captured before commit, so a screen-reader user gets the same confirmation a sighted user gets from the chip preview.
- This screen *is* the mechanism NFR-USE-01 is inspected against: every command registered via the front-end registry (architecture.md §9.3) must appear here with no exceptions, which is the acceptance criterion made literal rather than a separate audit spreadsheet.
