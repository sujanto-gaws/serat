# Component inventory — P1

Owner: frontend-designer. Tokens referenced below are from `tokens.json`. Every component is drawn in both themes (NFR-USE-03, NFR-USE-02; *Themes* below). Every component that carries text states which type family it uses, because that choice is not incidental in this system (see tokens.json `meta.principles`).

§9 adds the P2 field and cell components.

Cited requirement IDs are the ones a component exists to satisfy; screen specs in `screens/` carry the full FR/US list per screen.

---

## 1. App shell

**Title bar** (`layout.titlebar-height`, `typography.ui`)
- **P1 scope: vault name only.** architecture.md §9 places a lens switcher and a proposal-count badge in the title bar, but lenses beyond `Notes` are P3 and the AI review queue is P2 — both are **absent from every P1 screen in this set**, including this title bar. Left: window controls (platform-native). Centre/right: vault name, and the `.serat/` gitignore offer when eligible (`gitignore-offer.md`, docked to the tree, not the title bar itself). No default keybinding in the `⌘1..9` range is claimed for a lens switcher in P1 — that range is fully available and is spent instead on pane focus, below.
- When a lens switcher ships (P3), it will need its own keybinding scheme designed against whatever P1/P2 have claimed by then; this file does not reserve one in advance.

**Three-pane layout**: file tree (`layout.tree-pane-width-*`) | editor | context pane (`layout.context-pane-width-*`). Panes are separated by a 1px hairline (`color.role.border-hairline`), never a shadow. Each pane is independently collapsible at any width (`Cmd/Ctrl+B` tree, `Cmd/Ctrl+.` context pane; palette: `Toggle file tree`, `Toggle context pane`). A docked pane that is closed comes back with the same key, or with anything that goes to it (`Cmd/Ctrl+1`, `Cmd/Ctrl+3`, search, a new note); focus that was inside it goes to the editor. Below the pane's breakpoint the key opens and closes its flyover. A closed pane stays closed for this run only: nothing is stored, and there is no setting for it. **Closing a pane hides it and ends nothing in it** (#418): the search, the filter text, the scroll position and an open name prompt with what was typed are there when it comes back, and `Cmd/Ctrl+N` returns to the prompt. So the key closes the tree from its name prompt too: nothing is created unseen, since `Enter` cannot reach a hidden prompt, and nothing typed is lost. **While a docked pane is closed its title bar button shows** (`Files`, `Context`, `aria-expanded="false"`): pressing it docks the pane, moves focus into it, and the button goes. Without it nothing on screen says that a pane is there or how to get it back. The keys work while a status strip panel is open, which stays. Neither key does anything while the switcher, the palette or the tree's context menu is open. Below `layout.breakpoint-narrow` the context pane is a flyover, and below `layout.breakpoint-compact` the tree is one too and the editor is the only docked pane (*Side panes in a small window*, below).

**Side panes in a small window** (NFR-USE-01, FR-NAV-04; ADR-0014, #412). A collapsed pane shows only as a flyover over the editor, never beside it, and one at a time. It has the pane's width (at most 85vw), its own side of the window and `elevation.overlay`: it lies over text, so the no-shadow rule for docked panes does not apply.

| Event | What happens |
|---|---|
| The title bar button, `Files` (below compact) or `Context` (below narrow) | Opens its pane's flyover, closing the other, and moves focus into it: the tree; or the search panel when it is open, else the backlinks |
| The button again, or an `Esc` that nothing in the pane takes for itself, pressed in the pane or on its button | Closes it; focus is on the button |
| A press or focus in the editor column | Closes it and moves nothing. Focus elsewhere (title bar, status strip) leaves it open: it is not modal |
| `Cmd/Ctrl+1`, `Cmd/Ctrl+3`, search | Brings the pane up first. `Cmd/Ctrl+2` closes it by going to the editor |
| An overlay (switcher, palette) over it | `Esc` there returns to the pane, which stays |
| A note opened from the tree, a backlink or a search hit | Closes it and focuses what was opened. The tree's explicit "keep focus" open keeps it. The search panel stays open inside the context pane, so `Context` shows the results again |
| `Esc` in a search panel whose flyover the search itself opened | One press closes both. If the flyover was already open, it closes the search only and focus returns to the backlinks. When a hit opened from the search closed that flyover and `Context` shows the results again, one press still closes both |
| Focus that cannot return (the search panel or a name prompt closes, and where focus came from is hidden or was nowhere) | Goes to the editor, or to what stands in its place |
| A note that cannot be opened because the open one cannot be saved | The flyover stays open |
| The window grows past the pane's breakpoint | The pane docks; the flyover is forgotten, so the next shrink does not bring it up. A pane closed with `Cmd/Ctrl+B` or `Cmd/Ctrl+.` while docked stays closed, unless its flyover is up as the window grows. Focus that was on the pane's title bar button, which goes, moves to the editor |
| The window shrinks while focus is in the pane | The pane stays up as its flyover, with focus where it was. Otherwise it collapses |

**Where the document is** (FR-NAV-01, FR-EDT-01, NFR-USE-01). Wherever a rule here or in a screen spec sends focus to the editor or the document (`Cmd/Ctrl+2`, a pane closed with focus in it, a flyover, search or name prompt that closes, a strip panel's return and its fallbacks, the palette and the switcher returning, a jump within the open note), it means **what is on screen in the editor column**: the online-only pane, else a viewer, else the compare view while it is open, else the editor. The editor is never focused while something covers it, since what is typed would change a note nobody sees. On the compare view the view itself takes focus (`external-compare`, its root), not one of its buttons, so that a stray `Enter` chooses nothing; `Esc` there closes it, and `Tab` reaches *Keep mine*, *Take theirs* and *Back to editor*. The view is in the light DOM of the editor column, so the host finds it and focuses it, in the one function every such path goes through. The view is a `region` named *Compare with the file on disk*, with the focus ring (`--serat-focus-ring`) drawn inside its edge, since it fills the editor's place.

**What the compare view covers** (FR-EDT-01, FR-VLT-05, NFR-REL-01) is `inert` for as long as the view stands: the editor, the split preview, and the change notice or its dot. No `Tab`, `Shift+Tab`, key or paste reaches them. The cover is bound to the view's own state, so whatever takes the view away lifts it. The view goes when the user closes it or makes a choice in it, on a note or vault switch, when it cannot be drawn, and, if it was opened from the change notice, when a later change on disk merges and so ends the conflict. A deletion on disk does not take it away, and a merge does not take away a view opened from the status strip: the view and the cover stay. However the view goes, focus that was in it (or nowhere) returns to the editor with its caret and selection; focus that is elsewhere is left there.

**The two buttons** are text, not icons: `Files` and `Context`, at the right end of the title bar, shown below the pane's breakpoint and while its docked pane is closed. `Context` is the pane's name wherever it is named, and it holds more than one thing (backlinks, search, later the outline), so no content word would stay true; its `title` is `Backlinks and search results`. The accessible name is the visible word, with no `aria-label` (`aria-expanded` already says it opens and closes). Each is at least 24 by 24px, `small` in the `ui` face, `titlebar-text` on a transparent ground with a 1px border of that colour at 40%. While its flyover is open it is filled: `titlebar-text` ground, `titlebar-bg` text. Its focus ring is 2px of `titlebar-text` at a 2px offset, since the indigo ring does not show on the indigo bar.

**Status strip** (bottom of window, `typography.small`, mono for the hash/position fields): cursor `line:col` (mono), word count, index state (`Opening…`, with its reason when it has one / `Ready` / `Rebuilding…` / `Unavailable`; copy for `Opening` in `index-state-copy.md`, task #115 — never a blocking spinner over content, per architecture.md §9.1 "extraction/index state is shown on the file, not a global bar"; when `Unavailable` it is a button with a panel and `Try again`, `index-state-copy.md`, section *Index unavailable*), a failed save (never a successful one: `screens/editor.md`, *Saving and the status strip* and *The not-saved line*, the one strip item led by an `accent-error` dot besides the refused names), and two facts present only when true: the **refused-names count** (below) and **`index WAL pinned`** with its size (`IndexStatus.wal_pinned_bytes`; a quiet `text-secondary` fact, never an error, modal or colour alarm, and absent at `None`; NFR-PRF-03, NFR-REL-01). Facts read from the left; transient messages and the **theme control** (below) sit at the right end, the control last.

**A vault switch that waits for a save** (`screens/editor.md`, *A switch that waits for a save*; #441): after 2 s a line in the not-saved line, `vault not switched yet: still saving <path>`, with the button `Stay in this vault`. Its panel takes focus only if the person has done nothing else since asking to switch; pressing the line in the strip is part of the panel. Choosing a note that has to wait for that save gives the switch up. Opening another note that waits for the same kind of save says `<next> not opened yet: still saving <current>`, with `Stay on this note`; the last note chosen counts.

**A note shown as plain text** (`screens/editor.md`, *A note shown as plain text*; #398): a quiet `text-secondary` fact in the strip, `this note is shown as plain text; typing and saving work` (`plain text` when compact), with no action, gone when the full layout returns.

**Theme control** (`typography.small`, `ui`; specified in `index-state-copy.md`, section *The theme control*; NFR-USE-03, NFR-USE-01, NFR-USE-02, US-38). A text button, the last item at the right end of the strip: `Theme: System (dark)`, `Theme: System (light)`, `Theme: Light` or `Theme: Dark`. Each activation moves to the next of System, Light, Dark, and its accessible name says which comes next. No icon, menu or default binding; palette command `Theme: System / Light / Dark` (`theme.cycle`).

**Refused-names count and panel** (`typography.small`, `ui`; specified in `screens/file-tree.md`, section *Names not shown*; FR-VLT-01, NFR-SEC-06, US-01). A text button in the strip, `N names not shown` (`1000+` at the cap, nothing at none or absent), led by a 6px `accent-error` dot, announced through a separate visually hidden polite `role="status"` node (1s-debounced; the button text itself updates immediately and is not inside the region). It toggles a non-modal `role="dialog"` panel (overlay chrome per §5: `bg-overlay`, hairline, `radius.md`, `elevation.overlay`) listing each refused path (mono) with its reason (ui, `text-secondary`). It lives in the strip rather than the tree because the tree can be collapsed and the strip cannot. It also carries notes (#402), with other text while there are any (`screens/unread-notes.md`); with refused names alone it is as written here. Palette command `Show names not shown` (`vault.refused-names`), no default binding.

**Extraction off or unavailable** (`typography.small`, `ui`; copy in `index-state-copy.md`, section *Extraction off or unavailable*; FR-BIN-07..10, NFR-USE-03, ADR-0024 Amendment 3). One quiet `text-secondary` fact beside the index state (`ExtractionNotice.vue`), absent for `on` or an absent field. A disclosure button (`aria-expanded`) opens a non-modal panel (overlay chrome per §5) with the whole line, its description, the reported `detail` when there is one (#386), and `Hide until Serat closes`, which hides that reason only, for this run. `Esc`, focus leaving or a press outside closes it. Announced once through its own polite `role="status"` node. When the strip is crowded it is cut to no less than 10em, then wraps; its panel is placed as every strip panel (`index-state-copy.md`, *The strip when crowded*).

**Online-only count, list, mark and pane** (`typography.small`, `ui`; specified in `online-only-files.md`; copy in `index-state-copy.md`, section *Online-only files*; FR-VLT-12, US-43, NFR-USE-01). In the strip after the refused-names count: a text button with the cloud mark, absent at none or zero, toggling the same non-modal dialog chrome with paths (mono), sizes and one `Open` per row, in pages of 500. Palette command `Show files online only` (`vault.online-only`), no default binding. The components:

| Component | Variants and states |
|---|---|
| Cloud mark | tree row, switcher row, pane, strip, embed placeholder; `text-secondary`, decorative |
| Online-only pane | waiting, downloading (indeterminate, determinate), failed, gone, error |
| Online-only placeholder (embed, transclusion, preview) | online only, downloading, failed |
| Online-only list | loaded, empty, paged, index not ready, failed |

**The two list panels in a short window** (*Names not shown* and *Files online only*; NFR-USE-01, FR-VLT-12, #407). In a window taller than 520px nothing changes: the list scrolls and the rest of the panel stands still. At 520px and lower (`max-height: 520px`, a media query and no measuring) there is **one scroller, the panel**:

- The list does not scroll by itself and does not shrink: it is as tall as its rows. The sentence, the rows, the footnote and the pager scroll together.
- The heading row, with its close button, stays at the top of the panel, on the overlay background, with nothing showing above or through it. The panel's scroll padding is the row's height and 4px more, so neither a control reached by `Tab` nor its focus ring is under it: WebKitGTK scrolls to the control's box, not to the ring around it.
- **Keyboard:** nothing changes in what takes focus. The panel has it on opening, and arrows, `Page Up`, `Page Down`, `Home` and `End` scroll it. `Tab` goes to the close button, the list, then each row's control and the pager; on the list the same keys still scroll the panel. There is no inner scroller to get out of. `Esc` closes as before.

The other strip panels already scroll as one. The settings panel and the not-saved panel are each a tab stop with a name while their content overflows, and only then (#417): the settings panel is named by its strip button's text, the not-saved panel `Not saved`, or `Changes lost` when it holds a loss. **The smallest windows these two must work in** are 640 by 260px and 400 by 320px, with all of today's facts in the strip: at least 66px shows under the heading row, and any longer name is read by scrolling. In a smaller window the panel stays inside the window and everything in it can still be reached, with no promise of how much shows at once.

| Check | Window | Must hold |
|---|---|---|
| Short | 640×260, 400×320, both panels | The panel is inside the window and above the strip. The list's `scrollHeight` is its `clientHeight`. At least 66px of the panel shows under the heading row. Scrolled to the top and to the end, the heading and close button are wholly in view and the close button is hit at its centre |
| Short, keys | the same | With the panel focused, `End` brings the last of its content into view. `Tab` through it leaves each focused button wholly in view under the heading row. With the list focused, an arrow key scrolls the panel |
| Below the floor | 640×220 | As *Short*, without the 66px |
| Normal | 1280×720 | As built: the list is the only part that scrolls, and the heading, sentence and footnote are in view |

**Where focus returns from a strip panel** (NFR-USE-02, FR-NAV-01, #421). It is about the panels that take focus on opening, *Names not shown* and *Files online only*. `Esc` or `×` gives focus back to where it was:

| Opened from | Focus returns to |
|---|---|
| Its strip button | That button |
| A line in the search panel | That line's button (`screens/unread-notes.md`) |
| The command palette | What had focus before the palette. With the caret in the editor that is the editor, asked through its own `focus()`, since the element the document names there cannot take focus. That holds for the empty editor too, when no note is open |

If what it would return to has gone, or nothing had focus, the strip button takes it, and after that each panel's existing fallback; never `<body>`. Closing with the strip button leaves focus on the button, and a panel closed because focus moved elsewhere leaves it there. **A press outside** closes the panel, and what was pressed takes focus if it can; if it cannot, and the panel had the focus, focus returns as on `Esc`, so that typing still goes somewhere. A press that only moves focus to a box around where focus came from, or around the document, is such a press too: a scrollbar takes no typing, and WebKit focuses the scroller on it. Around the document, focus goes to the document (*Where the document is*) however the panel was opened, since the press says the reader is there; otherwise it returns as on `Esc`. The panels that do not move focus on opening are unchanged. **Built** for both panels (#421).

---

## 2. Navigation

**Tree row** (`layout.row-height-tree`, `typography.ui`)
- States: default, hover (`bg-surface-sunken`), selected (`bg-selected`, left 2px indigo rail instead of a full highlight box — keeps the row's text legible and avoids the "everything is a rounded card" tell), open-in-editor (bold weight, not colour, so colour stays reserved for interaction), pending (row painted with a 1px dashed `border-hairline` folder icon and no chevron until its listing lands — ADR-0015 §4), dragging (opacity 0.6, drop-target line in `accent-interactive`).
- Kind glyphs: folder (chevron + closed/open folder), note (the two-strip lontar mark reduction, 16px), asset (format-specific glyph: PDF, image, generic), **paired asset+sidecar** (asset glyph with a small brass dot at 4 o'clock — the one place a non-error, non-unsaved use of brass appears, meaning "this entry carries a metadata note folded into it").
- At ad90b5f the tree draws the rail only: the hover and selected washes are not built.
- Unsaved indicator: a brass dot to the left of the note name, replacing the kind glyph's position only while dirty (goal: one signal, not a glyph plus a dot).
- Depth: 16px indentation per level, no vertical guide rules (rules read as a spreadsheet; indentation alone is legible at ≤ 6 levels, which covers the benchmark vault's shape).

**Quick switcher** and **Command palette**: see their own screen specs. Both are the same overlay chrome — see §5 below.

**Backlinks pane row**: see `backlinks-pane.md`.

---

## 3. Editor

**Editor surface**: CodeMirror 6 host. Prose measure capped at `typography.measure.prose-max` (72ch), centred in the pane with generous side margins reclaimed as reading margin, not decoration — this is the single place in the shell where whitespace is the point.
- Rendered (live-preview) text: `typography.body-serif`, in `color.role.text-primary`, `prose` family.
- Revealed raw syntax (the line under the cursor/selection): `typography.mono-source`, in `color.role.text-secondary` for the marker characters (`**`, `#`, `[[`, `]]`) and `text-primary` for the content between them — so the eye can tell "structure" from "content" without colour-coding every token.
- Headings render in the `ui` family (Bricolage), deliberately breaking from the serif body: a heading is the app's structure imposed on the prose, not more prose. H1 `display`, H2 `heading-lg`, H3 `heading-md`, H4 `heading-sm`, H5 and H6 `heading-xs`. Full inline, block and Mode 2 rules: `screens/editor.md`, Live-preview typography; implementation reference: `live-preview.css`.
- Inline code / fenced code blocks: `mono-source`, on `bg-surface-sunken`, no border — a filled band reads as "this is data" without adding a rule.
- Wikilinks (resolved): `color.role.text-link`, a quiet 1px underline at rest (70% alpha) that goes solid on hover/focus; indigo against ink body text is 1.9:1, so colour alone cannot carry a link. Unresolved: `color.role.unresolved-link` (rust) with a dotted underline — colour alone is not the only signal (colour-blindness; NFR-USE-02 is P5 but the habit starts now).
- **Following** (`screens/editor.md`, *Following a link*; #439): what is drawn as a link opens on a click and has the pointer; raw text takes the text cursor and opens on `⌘` / `Ctrl`+click. A heading or block arrived at carries the **arrival mark** for 1.5 s: the `bg-selected` ground with a 2px `accent-interactive` rail, removed without a fade.
- Block reference / inline field markers (`^id`, `key:: value`): `mono-source`, `text-secondary`, always visible (never hidden by the reveal rule — they are structurally load-bearing, not typographic decoration). A field key that the note's type declares is weight 600 in `text-primary`; the other field marks are in §9.
- **Foldable callout** (`> [!tip]- Title` collapsed, `+` expanded; #152): a disclosure control on the title row. Leading CSS chevron (7 px box, 1.5 px borders in `currentColor`, 24 x 24 px hit target), `text-secondary` at rest, `accent-interactive` on hover and focus, hover fill `bg-surface-sunken` with `radius.sm`. Right-pointing when collapsed, turned 90 degrees when expanded, over `motion.duration.micro` (1 ms under reduced motion); the body is never animated. Collapsed shows a trailing `N lines hidden` in `typography.small`, `text-secondary`. The title row is `role="button"`, `tabindex="0"`, `aria-expanded`, `aria-controls` the body; the glyph is `aria-hidden`. A click on the glyph toggles the view only (no document change, no caret move); a click elsewhere reveals the source. Full rules and acceptance list: `screens/editor.md`, Callouts and the fold marker.
**Split-preview pane**: read-only render of the same document, `body-serif`, in a sibling pane separated by a hairline. See `editor.md`.

**Conflict notice**: see `external-change-notice.md`. Uses the "overlay" elevation token but is docked, not centred — it never blocks the buffer underneath (architecture.md §9.1: no modal on the write path).

---

## 4. Binary viewers

**PDF viewer chrome**: toolbar (`ui`, `small` icons) with page field (mono, editable, `Enter` jumps), page count, zoom, fit-width/fit-page toggle. Canvas area on `bg-surface-sunken`; the page itself is `surface-page`, white in both themes. Toolbar button text is `text-primary`, so it does not take the webview's own button colour. See `binary-viewers.md`.

**Image viewer chrome**: toolbar with zoom percentage (mono), fit/100%/zoom-to-selection. Checkerboard backdrop (`surface-checker` squares of 8px over the stage) behind transparent images — the one place a textured background is allowed, because it is information (this image has alpha), not decoration.

**Rendering rule for every image, everywhere it appears** (the image viewer, an editor embed, a split-preview render, a folded tree-row thumbnail if one ever exists): a plain `<img src="serat-asset://…">`, and nothing else — never `<object>`, `<iframe>`, inline SVG markup, or a sanitised HTML string inserted via `v-html`/`innerHTML`. This is one rule stated once here rather than re-derived per screen; `editor.md` and `binary-viewers.md` both point back to it. It holds for every raster and vector format alike, including SVG, which is otherwise the one image format capable of carrying script — `<img>` never executes an SVG's scripts, `<object>`/`<iframe>` can.

---

## 5. Overlays (palette, switcher, dialogs, tooltips)

Shared chrome for `command-palette.md` and `quick-switcher.md`:
- **Every floating layer takes this recipe**: the tree context menu, the external-edit notice, tooltips and the editor's floating bars use `--serat-surface-overlay` (one step lighter than the page in dark, where the shadow is `none`), `--serat-elevation-overlay` and a 1px `--serat-border-hairline`. They never use `--serat-surface-raised` (#F3F4F1, equal to the app background), which is for in-flow tints such as the callout body.
- Card: `bg-overlay`, `radius.md`, `elevation.overlay`, 1px `border-hairline`. In dark the shadow is `none`, and the lighter ground and the hairline carry the edge. The `scrim` role (clear in light, a dimming ink in dark) is **not built**: the layer behind the card is clear in both themes. Centred horizontally, upper-third vertically (never true centre — true centre reads as a modal that owns the whole window; upper-third reads as a tool you summon and dismiss).
- Input row: `typography.input`, `ui` family, no visible border once the card itself has the hairline — the input is the card, not a box inside it.
- Result rows: `typography.ui`, icon + label + right-aligned metadata (mono, `small`/`micro`) + keybinding chip where relevant.
- Matched characters: `color.role.accent-interactive`, `weight 600` — never a background highlight (a highlighted substring inside a highlighted row is the generic-AI tell; bolding the matched letters in the accent colour is legible and quieter).
- Empty/no-match state: one line, `text-secondary`, states what to do next (see writing guidance — never "No results found." alone).
- Keyboard: `↑↓` move, `Enter` accept, `Esc` dismiss, all overlays close on focus loss to a non-overlay element.

**Keybinding chip**: `mono`, `micro`/`small`, `bg-surface-sunken`, `radius.chip`, 1px `border-hairline`, one glyph per physical key (`⌘` `⇧` `⌥` `⌃` `↵` `⎋` `⇥` on macOS; `Ctrl` `Shift` `Alt` `Enter` `Esc` `Tab` spelled out on Windows/Linux, since those platforms have no single-glyph convention) joined with no separator character (not `Cmd+K`, but two adjacent chips `⌘` `K` — a chip pair reads as "these two keys", a plus sign reads as arithmetic).

**Non-modal notice** (conflict notice, gitignore offer): docked card, `elevation.overlay`, anchored to the pane it concerns (editor for conflicts, tree for the gitignore offer) rather than to window centre. Dismissible by `Esc` **when the card itself has focus** — but `Esc` on a notice with unresolved state (the conflict notice) parks it rather than discarding the choice, and does not compete with `Esc` bindings already owned by the content the notice sits over (CodeMirror's own `Esc` handling keeps working while the editor has focus and the notice is simply showing) — see `external-change-notice.md` and §7's conflict-notice keybinding scope note.

---

## 6. Buttons, inputs, chips

**Button**: `ui-medium`, `radius.sm`, 1px `border-hairline` by default (secondary), filled `accent-interactive` / `text-on-indigo` for primary, filled `accent-error` for destructive. No pill shape, no drop shadow. A destructive button's text is `text-on-indigo` too. Hover moves the fill/border to the `-hover` role (darker in light, lighter in dark); no scale or lift transform (motion is reserved for state that actually changed, per the frontend-design skill's motion guidance).

**Text input / search field**: `typography.input`, `bg-surface`, 1px `border-input`, `radius.sm`; focus replaces that border with `border.focus-ring` (2px indigo) rather than adding a glow — a ring, not a halo.

**Filter chip** (the search panel's single `[key:value]` term): `mono`, `small`, `accent-secondary-bg` fill (brass tint, because a filter is an earned, secondary annotation on a query, not a primary action), but **`text-primary` (ink) for the text itself, not `accent-secondary`** — brass-on-brass-tint measures 2.45:1, well under the 4.5:1 body-text minimum this file's own accessibility baseline sets; ink on the same tint clears it comfortably while the fill still carries the brass association. Brass stays reserved for the chip's border and its close (×) glyph, where it's decorative reinforcement rather than the only way to read the label. A close (×) target ends the chip.

**Status dot**: 6px circle. Brass = unsaved / attention (pending tree entry, sidecar fold). Rust = error/unresolved/refused. Never both meanings on the same token — see tokens.json's `unsaved-dot` vs `unresolved-link` vs `conflict-*` roles, which are named separately even though two of them render brass, so a future change to one cannot silently change the other.

---

---

## 7. Master keybinding table — P1 defaults, conflict-free

Every P1 default binding, in one place, so it can be checked once for the registry's own invariant (architecture.md §9.3: "no two commands share a binding in the same `when` context") rather than re-derived per screen. Each screen's own Keyboard map is a subset of this table; where a screen's table and this one would ever disagree, this one is authoritative. `⌘` is `Ctrl` on Windows/Linux throughout, per the keybinding-chip convention in §5. All bindings are rebindable (FR-NAV-06, `command-palette.md`) — "default" describes what ships, not what's fixed.

### Global (available regardless of which pane has focus)

| Binding | Command | Screen |
|---|---|---|
| `⌘K` | Command palette | `command-palette.md` |
| `⌘O` | Quick switcher | `quick-switcher.md` |
| `⌘S` | Save now | `editor.md` |
| `⌘⇧F` | Open/focus search panel (vault-wide) | `search-panel.md` |
| `⌘⇧↵` | Focus query result; from a result, edit its query | `query-block.md` |
| `⌘B` | Toggle tree pane | §1 above |
| `⌘.` | Toggle context pane | §1 above |
| `⌘1` | Focus tree pane | `editor.md`, `file-tree.md` |
| `⌘2` | Focus editor pane | `editor.md` |
| `⌘3` | Focus context pane (outline/backlinks) | `editor.md`, `backlinks-pane.md` |
| `⌘N` | New note (in the currently-selected tree folder, or vault root) | `file-tree.md` |
| `⌘⇧N` | New folder | `file-tree.md` |
| `⌘⇧M` | Toggle live preview / split mode | `editor.md` |
| `⌘⇧L` | Insert link to selected file (tree-selection-scoped; greyed in the palette when nothing's selected, per the "unavailable in context" convention in §5/`command-palette.md`) | `file-tree.md` |
| `⌘⇧T` | *Reserved*: reopen closed tab (standard editor convention; not one of the nine screens specified here, named so nothing else claims the chord) | — |

### Local to the tree pane (`when` tree-focused)

| Binding | Command |
|---|---|
| `↑` `↓` | Move selection |
| `→` `←` | Expand / collapse (or open a note without moving focus) |
| `Home` `End` | First / last visible row |
| `↵` | Open selected |
| `⌘↵` | Open in new tab |
| `F2` | Rename (all platforms — see `file-tree.md` for why `↵` is not overloaded to also mean rename) |
| `⇧F10` / Menu key | Context menu |
| `⌘F` | Filter tree (**local** — distinct from the global `⌘⇧F` vault search above; the two can never fire for the same keypress because only one `when` context is active at a time) |

### Local to the refused-names panel (`when` that panel has focus)

| Binding | Command |
|---|---|
| `Esc` | Close; focus returns to the status-strip count |
| `↑` `↓` `PageUp` `PageDown` `Home` `End` | Scroll the list (native, on the list container) |

Opening it has no default chord: `↵`/`Space` on the focused strip count, or the palette command `Show names not shown`.

### Local to the online-only pane (`when` that pane has focus)

| Binding | Command |
|---|---|
| `Esc` | Cancel the download (only while one is running) |

### Local to the backlinks list (`when` backlinks-focused)

| Binding | Command |
|---|---|
| `↑` `↓` | Move through entries |
| `↵` | Open focused entry |
| `⌘↵` | Open focused entry in new tab |

### Local to an overlay — quick switcher / command palette (`when` that overlay is open)

| Binding | Command |
|---|---|
| `↑` `↓` | Move selection |
| `↵` | Open / run selected |
| `⌘↵` | Open in new tab (switcher only — the palette has no "new tab" concept) |
| `Esc` | Dismiss |
| `⌘R` | Start rebinding the selected row (palette only) |

### Local to the editor (`when` editor-focused)

| Binding | Command |
|---|---|
| `⌘↵` | Follow link/URL under cursor — wikilink resolves in-app; web and email addresses open outside Serat (`screens/editor.md`, *Following a link*) |
| `[` `[` + 2 chars | Opens the switcher inline, in link mode |
| `Tab` | Accept completion, only while a completion popup is open (`screens/inline-fields.md`) |

### Local to a query table cell (`when` a cell is focused; `screens/table-cell-edit.md`, not built yet)

| Binding | Command |
|---|---|
| `F2` | Edit the cell (also `↵` when it holds no link) |
| `⌘Z` `⌘⇧Z` | Undo / redo a view write |

### Local to the search panel (`when` search-panel-focused)

| Binding | Command |
|---|---|
| `↵` | Run search (also auto-runs 250ms after the last keystroke) |
| `↓` `↑` | Move through results |
| `↵` (on a result) | Open focused result |
| `⌘↵` (on a result) | Open in new tab |
| `⌘↵` (on the "Load more" row) | Load next page |
| `Backspace` (cursor right after the filter chip) | Remove the active `[key:value]` chip |
| `Esc` | Close panel |

### Local to the PDF viewer (`when` PDF-viewer-focused)

| Binding | Command |
|---|---|
| `→` `←` (also `PageDown`/`PageUp`) | Next / previous page |
| `⌘G` | Jump to page field |
| `⌘+` `⌘-` | Zoom in / out |
| `⌘0` | Toggle fit width / fit page |
| `⌘F` | pdf.js's own built-in find bar — inherited, not registered in Serat's command registry, and scoped to this `when` context so it never collides with the tree's `⌘F` above |

### Local to the image viewer (`when` image-viewer-focused)

| Binding | Command |
|---|---|
| `⌘+` `⌘-` | Zoom in / out |
| `⌘0` | Toggle fit / actual size |
| `⌘⇧0` | Reset pan to centre |

### Local to a pending external-change conflict

`⌘⇧K`/`⌘⇧O`/`⌘⇧D` (below) are scoped `when` that note's conflict notice is active, same as any other contextual binding. **`Esc` is scoped more narrowly still — `when` the notice card itself holds focus, not merely "a conflict is pending for this note".** The editor buffer under the notice stays fully focusable and editable while a conflict is pending (per the notice's own Layout section), and CodeMirror binds `Esc` for its own purposes there (closing autocomplete, dropping a multi-cursor selection, exiting search-in-note, etc.) — those must keep working normally while the user is typing. So: `Esc` while the **editor/buffer** has focus runs CodeMirror's own `Esc` handler, untouched; `Esc` only minimises the conflict notice when focus is **on the notice itself** (its buttons, or the notice landed focus when it first appeared and hasn't been moved away — see `external-change-notice.md`'s "focus **not** stolen" note, which means in practice the user has to `Tab` to the notice, or click it, before `Esc` there means "minimise" rather than "whatever CodeMirror does"). The minimised tab indicator is a third, separate focus target with its own `↵`-to-reopen binding (`external-change-notice.md`), not reachable via a global `Esc`.

| Binding | Command |
|---|---|
| `⌘⇧K` | Keep mine |
| `⌘⇧O` | Take theirs (**not** `⌘⇧T`, reserved above for reopen-closed-tab) |
| `⌘⇧D` | Open compare |
| `Esc` (**only** when the notice card has focus) | Minimise the notice (does not resolve the conflict) |

### Local to the `.serat/` gitignore offer (`when` that card has focus)

| Binding | Command |
|---|---|
| `↵` | Add to .gitignore (the card's default button) |
| `Esc` | Not now |

---

## Accessibility baseline (applies to every component above)

- Every interactive element reachable by `Tab`/`Shift+Tab` in visual order; overlays trap focus while open and return it to the invoking control on close.
- Visible focus indicator on every focusable element, never `outline: none` without a replacement (*Keyboard focus* below).
- Colour is never the only carrier of a state: unresolved links get a dotted underline, conflicts get an icon and a label, errors get text, not just rust fill.
- Hit targets ≥ 24×24px even where the visual glyph is 16px (tree row kind icons, chip close buttons).
- `prefers-reduced-motion` collapses overlay open/close to opacity-only per `tokens.json` `motion.reduced-motion`.
- All body/prose text meets 4.5:1 contrast against `bg-app`/`bg-surface`; `text-tertiary` is for disabled text and decorative marks only; counts, timestamps, paths and result metadata use `text-secondary`. Both themes: pairs and ratios in `theme-matrix.md`.
- A selected row (tree, overlay, search, backlinks) carries the 2px `accent-interactive` rail: the `bg-selected` wash alone is only 1.10 to 1.51:1 against its grounds.
- Focus on the title bar uses `titlebar-text`, not `border-focus`.

## Themes (NFR-USE-03, US-38)

- Components read roles only. A theme is one reassignment of the roles, so a component needs **no dark rule of its own**. A literal colour, or a ramp or brand variable, outside `tokens.css` fails `app/src/styles/literals.test.ts`.
- System follows the OS; Light and Dark are forced by `data-theme` on the root (`index-state-copy.md`, *The theme control*). Each theme sets `color-scheme` and `accent-color`, so native controls and scrollbars follow. CodeMirror's `darkTheme` facet follows too.
- What differs by more than a colour value: the overlay shadow is `none` in dark; `text-on-indigo` is paper in light and ink in dark; PDF pages stay white and images are not recoloured.
- Every pair and ratio is in `theme-matrix.md`, checked by `app/src/styles/contrast.test.ts`.
- Not built: the `scrim` behind overlays (§5); `forced-colors` and `prefers-contrast` rules (P5, theming study task 11).

## Keyboard focus (NFR-USE-02)

**The ring** is `outline: var(--serat-focus-ring)` with `outline-offset: var(--serat-focus-ring-offset)`: 2px `border-focus`, at least 3:1 on every ground in both themes (`theme-matrix.md`; `border-focus` has the value of `text-link`, so the text table covers the grounds the component table does not list) except two: the light title bar (1.00:1; its row below covers it) and the white PDF page (`surface-page`) in dark (2.00:1; nothing on the page takes focus today, so anything that later does needs its own ring). No new token is needed.

### What to build

**Not built at ad90b5f** unless the *Today* column says so; what is not built is P5, task #372 (NFR-USE-02 is P5).

| Surface | Rule | Today |
|---|---|---|
| Everything focusable | One global rule in `style.css`: `:focus-visible` draws the ring | Not built. Unstyled controls show the webview's default ring, whose contrast nobody has checked |
| Title bar | `.titlebar :focus-visible` takes `outline-color: var(--serat-titlebar-text)` | Built |
| Scrolling or clipped containers and rows: viewer pane, PDF and image viewers, online-only pane, compare view, backlinks list | `outline-offset: -2px`, so the ring is not clipped | The compare view is built (#422). The PDF and image viewers have `outline: none` and nothing in its place; so does the backlinks list while it is the tab stop |
| Tree (`aria-activedescendant`) | While the tree has `:focus-visible`, the active row takes the ring, inset. The rail alone stays when focus is elsewhere | Not built: the rail looks the same with and without focus |
| Selected or active row in an overlay, the tree context menu, search results and backlinks | The 2px `accent-interactive` rail on the `bg-selected` wash | Not built: the wash alone, 1.10 to 1.51:1 against its ground. A row that takes DOM focus also shows the webview's ring |
| Overlay input | An inset 2px `border-focus` underline instead of the ring | Built |
| Editor | The 2px `accent-interactive` caret is the indicator; no ring around the pane | Built |
| Strip text buttons (theme, extraction) and prose links | The ring | Built |
| Other strip text buttons (names not shown, online only, settings) | The ring, from the global rule | Underline and `text-primary`, with the webview's ring |
| Query block, callout title | The ring | Built (the same 2px `border-focus`, written out) |
| Comment at `app/src/editor/livePreview.css:62`, and the same line of `live-preview.css` (the two change together) | It says what the Editor row says | It says the pane carries the focus ring, which it does not |

---

## 8. Query block (`query-block.md`; FR-VIW-01, FR-STR-10, NFR-USE-02, US-11, US-12, US-13)

The rendered `sq` fence. All text is in the `ui` family except the quoted source (`mono`) and the gallery's title cover (`prose`). Keys local to a focused result are in `query-block.md`, *Keyboard map*.

| Component | Variants and states |
|---|---|
| Query block | loading, result, empty, truncated, stale, refused, error |
| Warning band | costly, unresolved link, compiler warning; above the view, `accent-secondary` rule |
| Refusal | too expensive, types updating, index unavailable, failed; `accent-error` rule |
| Query error | heading, message, position, quoted line with wavy underline, `Edit query` button |
| Result table | header rest, hover, focus, ascending, descending, not sortable; group header row; note-link column |
| Result cell | text, number, date, Bool glyph pair, wikilink resolved and unresolved, list, missing, uncoerced |
| Result list | flat, grouped |
| Result board | column with header and count, `No value` column, stacked (narrow) |
| Result calendar | month grid, today, day overflow collapsed and open, undated list, agenda (narrow) |
| Result gallery | card with image cover, card with title cover, grouped |
| Truncation line | cut, cut and locally sorted |

---

## 9. Fields and cells (`screens/inline-fields.md`, `screens/table-cell-edit.md`, `screens/type-warnings.md`; FR-EDT-05, FR-VIW-05, NFR-USE-02)

No new token. Reused: the completion popup of `[[`, the status dot (§6), the overlay recipe (§5), the cloud mark (§1), `serat-marker`. New because nothing fitted:

| Component | Variants and states |
|---|---|
| Field mark | key declared (600, `text-primary`), key undeclared (dotted underline), no judgement; value does not fit (wavy `accent-error`); brackets as markers |
| Field completion | a second source in the `[[` popup: name in mono, kind detail, type heading, one inert row when there is nothing to offer |
| Cell editor | text, number, date (one-line input in the row); choice list (enumeration, boolean) |
| Cell mark | writing (brass dot), refused (rust dot and dashed underline), read-only (dashed focus ring) |
| Cell message | the full-text box of a windowed table, in refusal colours, with action buttons |
| Type warnings bar | `screens/type-warnings.md`: the query warning band docked at the bottom of the editor pane; closed, open, types updating, as last saved |
