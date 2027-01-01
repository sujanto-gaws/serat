# Screen: Editor — hybrid live preview and split-preview fallback

Serves: FR-EDT-01, FR-EDT-02, FR-EDT-03, FR-EDT-10, FR-NAV-06, NFR-PRF-02, NFR-CMP-01 · US-02, US-03, US-08, US-35
Design basis: architecture.md §9.3, ADR-0006 (CodeMirror 6 decorations), ADR-0016 (patch saves, coordinates), §3.3 (reconciliation)

## Layout

```
┌ title bar (vault name — lens switcher and proposal count are P2/P3, absent in P1) ┐
├ tree │ ─────────────── editor pane ─────────────────── │ context pane ┤
│      │  [tab strip: open notes, unsaved = brass dot]    │  outline /   │
│      │  ┌──────────────────────────────────────────┐    │  backlinks / │
│      │  │        72ch measure, centred              │    │  (P2: props) │
│      │  │        Source Serif 4 body                 │    │              │
│      │  │        headings in Bricolage Grotesque      │    │              │
│      │  └──────────────────────────────────────────┘    │              │
├──────┴──────────────────────────────────────────────────┴──────────────┤
│ status strip: line:col (mono) · words · index state · save state        │
└───────────────────────────────────────────────────────────────────────┘
```

Two editor modes, one document, one command registry (architecture.md §9.3: "editing capability is identical in both modes, because it is the same editor").

## Mode 1 — Hybrid live preview (default, `editor.live_preview = true`)

- Formatting renders inline: `**bold**` shows as **bold** text with the `**` markers hidden, `# Heading` shows as a styled heading with the `#` hidden, wikilinks render as styled link text, tables render as a `StateField` block widget.
- **Reveal rule** (FR-EDT-02): a line is shown "raw" — markers visible and editable — only while the selection intersects it. Raw means the markers: they take `mono-source` styling in `text-secondary`, and the text between them keeps its rendered face, so the caret never sees a line change typeface under it (Live-preview typography, below). Leaving the line hides the markers again **within one frame** (the acceptance criterion, literally: architecture.md §9.3's frame-budget discipline applies here too — no debounce on reveal/hide).
- Cursor entering a bold span: `**` appears in the same frame, with no fade. This replaces an earlier 120ms fade: FR-EDT-02's criterion is one frame, and CodeMirror recreates the marker spans on edits, so an entry animation would replay on every keystroke typed on the line.
- Block widgets (tables, embeds, callouts) are inert until clicked/selected; clicking one line inside a table reveals that line's raw `|` syntax the same way, the rest of the table stays rendered.
- **Pictures** (`![[image.png]]`, `![[image.png|300]]` and `![alt](image.png)`; *Pictures*, below) render as a plain `<img>` element whose `src` is the `serat-asset://` URL for that path (ADR-0017), and nothing else: never `<object>`, `<iframe>`, inline SVG markup, or the sanitised HTML string inserted via `v-html`/`innerHTML`. This applies identically to the split-preview pane and to any embed nested inside another note's render — see components.md §3/§4 for the rendering rule stated once, generally, so it doesn't need re-deriving per surface.
- Obsidian syntax Serat doesn't render (Dataview blocks, plugin fences) shows as plain `mono-source` text with a thin left rule in `text-tertiary` and a small inline label "not rendered by Serat" the first time it's seen per session (dismissible), never rewritten (C-01).
- **External `http(s)://` links** render the same as a resolved wikilink visually (`text-link`, a quiet underline at rest that goes solid on hover/focus, as Live-preview typography specifies) but never navigate the app window on click, hover or hover-adjacent movement. Hovering shows the full URL in a tooltip (so the destination is known before committing to it — the same reasoning as a normal browser's status-bar preview). Only an explicit act opens it (*Following a link*, below) — and it opens in the **system default browser**, via the shell-open command, never inside the webview. Nothing about an external link is prefetched, resolved or fetched by Serat at render time (NFR-SEC-01: the app makes no network request the user didn't directly cause) — this holds identically in live preview, split preview and inside embeds.

### Pictures (#459; FR-EDT-02, FR-EDT-10, NFR-USE-02, NFR-SEC-01, US-02)

**Not built** for `![alt](address)`. Which file an address names, and what counts as outside the vault: architecture.md §9.3, *Pictures written `![alt](address)`*. This section is what the person sees and hears, in live preview and in the split preview, and it is one treatment for both spellings.

**A drawn picture** stands where its source stood, in the line, `max-width: 100%`, `height: auto`, no radius, frame or caption. A width is read from `![[image.png|300]]` only; `![a|300](x.png)` keeps all of `a|300` as its alt text. A picture inside a link stays part of the link, and following it does what following the link's words does.

**What a screen reader hears.** The picture's `alt` is the alt text as the Markdown reader gives it, without markers, set as text. With none (`![](x.png)`), and for `![[…]]` without one of its own, it is what `![[…]]` uses today: the target, or for `![](…)` the file's name. It is never empty: an author who wrote no alt text has not said that the picture is decoration. A picture is no tab stop, and neither it nor a mark is a live region.

**A picture that is not drawn leaves a mark,** plain text in the line, `text-secondary`, in the size of the text around it, breaking anywhere so that a long address never widens the column. It is not a link or a button, has no icon and no error colour, and is read in its place in the sentence. `…` is the alt text, or else the address as written, cut after 120 characters and escaped as untrusted text. With neither (`![]()`) the mark is `[image not loaded]`, with no colon.

| Why | Mark |
|---|---|
| The address is on the web (`http:`, `https:`, or it starts with `//`) | `[web image, never downloaded: …]` |
| Any other address outside the vault's rules (`data:`, `file:`, a drive letter, any other scheme) | `[image not shown, not a file of this vault: …]` |
| No such file, a path that leads out of the vault or names nothing, a file that is no picture, or a picture that fails to load | `[image not loaded: …]`, as `![[…]]` says today |

The first two say that Serat has decided not to, so that nobody waits, retries or looks for a setting. The last is something the person can mend: the file or the address. Nothing outside the vault is ever asked for, so the first two are known at once and never turn into pictures. A web address is read by putting the caret on the line, or in the source pane.

**Before the answer is final** nothing is marked: a mark that a picture then replaces would have said something untrue. An answer is final when it names a file, or when the index has answered; until the index is ready, "no file" only means that the tree knows notes. Until then the words stand as plain text, with no mark and no style of their own, in both views: for `![alt](address)` the alt text, or else the address as written, cut and escaped as in a mark; for `![[…]]` the alias, or else the target (a width is not an alias). The picture or the mark replaces them with no key press and no announcement. While the index is unavailable they stay. The marks that need only the address, web and other addresses outside the vault, and an empty address, are shown at once. A picture added while the note is open is drawn in both views with no key press.

**Online only.** The placeholder of `![[…]]`, with *Download* (`online-only-files.md`, *Embeds, transclusions and previews*). Drawing it downloads nothing. *Download online-only file* acts on it too when the caret is in `![alt](address)`, which is the keyboard route while the source shows.

**The caret.** While the selection touches a line of the picture, live preview shows the source, markers and address as for a link's, and neither picture nor mark. It is drawn again in the frame the caret leaves. A click on a picture or a mark puts the caret there; the placeholder's buttons do not. The split preview does not depend on the caret.

**What stays as written,** with no picture and no mark:

- In a table or callout of the live preview, both spellings (the owner's open question, FR-EDT-02). The split preview draws them.
- In live preview, the reference form `![alt][r]`, until #437. The split preview draws it.
- What is not a picture in CommonMark, such as `![a](my pic.png)` with a bare space.

### Callouts and the fold marker (#152; FR-EDT-01, FR-EDT-02, NFR-USE-01)

A callout whose first line carries Obsidian's fold marker (`> [!tip]- Title` collapsed, `> [!tip]+ Title` expanded) renders as a title row and a body. Since #146 a collapsed one hides the body, and nothing said so: it read as an empty callout. The fix is a disclosure control on the title row. Callouts with no marker, or with an empty body, are not foldable and show no glyph, no count and no `aria-expanded`.

- **Glyph.** The app has no icon library yet, so the glyph is a token-based CSS chevron, not an imported icon: a 7 px square with a 1.5 px right and bottom border in `currentColor`, turned 45 degrees so it reads as a right-pointing chevron. It sits at the **leading edge** of the title, before the title text, where a file-tree row's chevron sits (`components.md` file tree). It is 16 px wide visually, in `color.role.text-secondary` at rest and `color.role.accent-interactive` on hover and focus. The hit target is 24 x 24 px (the `components.md` accessibility rule) and extends into the title row's leading padding, so the title text does not move.
- **Rotation.** Collapsed points right. Expanded points down (a further 90 degrees clockwise). The turn is a `transform` transition over `motion.duration.micro` (120 ms) with `motion.easing.enter`: it answers the person's click, so it is earned. **Reduced motion:** the duration collapses to 1 ms, so the glyph snaps. The body itself is never animated, because a height transition would run layout inside the frame budget (§9.3); it appears and disappears in the frame of the click.
- **Count.** Collapsed shows a trailing one-line count at the title's right end: `3 lines hidden`, `1 line hidden`, in `typography.small` and `color.role.text-secondary` (not `text-tertiary`, which fails 4.5:1 on `bg-surface`). The number is the body's non-blank source lines. Expanded shows nothing, because the body is the count. The count tells a reader that content exists and roughly how much, which the glyph alone does not.
- **Semantics.** The title row is `role="button"`, `tabindex="0"`, with `aria-expanded="false"` (collapsed) or `"true"` (expanded) and `aria-controls` naming the body's id. Its accessible name is the title text followed by the count when collapsed (for example "Remember to rebase, 3 lines hidden"), so no `aria-label` overrides it. The glyph is `aria-hidden="true"`. The body is `hidden` while collapsed, so a screen reader does not read it.
- **Hover and focus.** Hovering the glyph sets `cursor: pointer` on it and paints its 24 x 24 box in `bg-surface-sunken` with `radius.sm`. Keyboard focus on the title row shows `border.focus-ring` with `border.focus-ring-offset`. The callout's own colours are unchanged and no shadow is added.
- **Interaction ruling.** A click that lands on the glyph's 24 x 24 box **toggles the fold in the rendered preview and does nothing else**: the caret does not move, the source is not revealed, and the widget stays rendered. The widget returns `true` from `ignoreEvent` for events whose target is inside the glyph box (and calls `preventDefault` on its `mousedown`), so CodeMirror does not turn the click into a selection. A click anywhere else on the callout, the title text included, keeps today's behaviour: `ignoreEvent` returns `false`, the caret lands in the block and the raw `> [!tip]- Title` source is revealed (FR-EDT-02). Only the glyph is split off, so each action stays one click: the title text and body remain the pointer route to the source.
- **View state, never bytes.** Toggling changes only the view. It dispatches no document change, so nothing is patched or saved, the unsaved dot does not appear, undo history is untouched, and the `-` / `+` marker stays exactly as written (C-01, C-04). The initial state comes from the marker each time the note is opened. Within a session the toggled state survives re-rendering (the widget is rebuilt on edits) and survives the caret revealing and re-hiding the source; it is held in editor view state keyed by the callout's position in the note, carried through edits and dropped when the callout is deleted; a fresh editor state reads the marker again. It is not written to the file, the index or the vault.
- **Keyboard.** Tab and Shift+Tab move between the title rows of foldable callouts; `Enter` and `Space` on a focused title row toggle it; `Esc` returns focus to the text caret where it was. The palette command **Toggle callout fold** toggles the callout containing the caret (rendered or revealed) with no focus change. It needs no default chord, so the binding set in `components.md` §7 is unchanged; a user can bind one (FR-NAV-06). Reaching the source by keyboard is unchanged: arrowing the caret into the block reveals it.

**Acceptance (one vue-frontend-dev task):**
1. A `-` callout with a non-empty body renders the right-pointing glyph, the title, `N lines hidden`, `aria-expanded="false"` on the title row and a `hidden` body. A `+` callout renders the down-pointing glyph, no count and `aria-expanded="true"`. A callout with no marker, or an empty body, has none of these.
2. Clicking the glyph toggles glyph, count, body and `aria-expanded` together. The document string, dirty state and undo stack are identical before and after (unit-tested), and the caret does not move.
3. Clicking the title text or the body reveals the raw source as before.
4. The toggled state survives an edit elsewhere in the note and revealing then leaving the callout; reopening the note restores the state the marker gives.
5. Tab reaches each foldable title row; `Enter` and `Space` toggle; the focus ring is visible; the palette command exists and toggles.
6. Glyph and count use only the tokens named above; under `prefers-reduced-motion: reduce` the turn takes 1 ms; the hit target is 24 x 24 px.
7. A collapsed title's accessible name is the title plus the count, and the glyph is hidden from assistive technology.
8. The keystroke path is unchanged: no layout measurement is added to a transaction with no callout in range (NFR-PRF-02).

### Live-preview typography (#103; FR-EDT-01, FR-EDT-02, FR-EDT-10, NFR-USE-01, NFR-PRF-02)

Until now the reveal rule hid the Markdown markers and nothing styled what was left, so a note read as unstyled text. This section is the whole typographic contract for Mode 1, the Mode 2 source pane and the Mode 2 preview pane. It adds no new decision about behaviour; every size is a step on the `tokens.json` scale.

**Files.** `tokens.css` is every `--serat-*` custom property, generated from `tokens.json` and installed with both theme blocks. `live-preview.css` is the reference stylesheet for the classes below. Both live in `docs/03-design/ui/` and are installed into `app/` by copying (`app/src/styles/tokens.css`, `app/src/editor/livePreview.css`), because the design folder is not importable from the app.

**The idea.** Two voices on one page. The note is Source Serif 4, the vault's voice, set at 17/28 on a measure tuned for reading. Structure is Bricolage Grotesque, the app's voice: headings are the app's structure laid over the prose, so they change typeface as well as size. Mono appears only where the machine speaks: revealed markers, code, properties. Nothing is decorated; hierarchy comes from size, weight, one rule on quotes and one fill on code.

**Themes.** Ramp names in brackets (`indigo.200`, `brass.100`) and single ratios in this section are light's. Dark takes the same roles with its own values (`theme-matrix.md`); the editor needs no dark rule of its own. CodeMirror's `darkTheme` facet follows the theme.

#### Column and rhythm

| Property | Value | Why |
|---|---|---|
| Body | `body-serif`: Source Serif 4, 17px / 28px, `text-primary` | 28px is the baseline; every block is a whole number of 28px lines except heading padding. |
| Column | `max-width: 72ch` (`typography.measure.editor`, equal to `measure.prose-max`), centred, 24px side gutter (`space.7`) | Measured with the real Source Serif 4 at 17 / 28 on six full lines at 1400px: 64ch gave 61.8 characters on average, 68ch 67.8, 72ch 72.4 (71 to 74), 76ch 75.0 (73 to 80). 72ch is the smallest value inside the 66 to 80 target with margin on both sides. |
| Content padding | `.cm-content` padding-top 16px (`space.5`), bottom 24px (`space.7`) | Not 24px on top. With CodeMirror's 24px scroll margin and a 34 / 40 H1, a 24px top padding left Control+Home 6px short of scrollTop 0. |
| Paragraph gap | One blank line (28px). Blank lines are never shrunk | A shortened blank line would grow to 28px on the first character typed into it, a jump under the caret. |
| Heading space | Padding on the heading line: H1 16 above and 4 below, H2 12 above and 2 below, H3 8 above, H4 to H6 none; none for a heading that opens the note | CodeMirror measures lines, not margins. The blank line before a heading is still there; the padding adds to it. |
| Caret | 2px `accent-interactive` | The same indigo as every interactive thing; ink would be invisible against the text. |
| Selection | `bg-selection` (`indigo.200`), ink text 12:1 | `bg-selected` (`indigo.100`) is too faint on `bg-surface` to see a selection. |
| Active line | No wash | The reveal rule is the only line-level signal. |

#### Headings

| Level | Scale step | Size / line | Weight | Notes |
|---|---|---|---|---|
| H1 | `display` | 34 / 40, -0.025em | 700 | The note title when the author writes one. |
| H2 | `heading-lg` | 28 / 34, -0.02em | 700 | |
| H3 | `heading-md` | 23 / 29, -0.015em | 700 | |
| H4 | `heading-sm` | 19 / 26, -0.01em | 700 | |
| H5 | `heading-xs` | 17 / 28, -0.005em | 700 | Same size as the body, told apart by face and weight. |
| H6 | `heading-xs` | 17 / 28, -0.005em | 600 | `text-secondary` (8.3:1). |

All in the `ui` family, `text-primary` unless stated, `text-wrap: balance`. The ratio between steps is about 1.2, so five sizes stay distinguishable without a heading outweighing the page. This replaces the three-step mapping in `components.md` section 3. Each heading line carries `role="heading"` and `aria-level` (Accessibility, below).

#### Inline

| Markdown | Rendered | Class |
|---|---|---|
| `**bold**` | Source Serif 4 weight 700 | `serat-strong` |
| `*italic*` | Italic face (bundled; never synthesised oblique) | `serat-em` |
| `~~strike~~` | Line-through 1px, `text-secondary` | `serat-strike` |
| `==highlight==` | `bg-highlight` (`brass.100`) fill, ink text, `radius.sm`, 0.15em side padding. Ink on brass.100 is 14.4:1; brass is never a text colour (brass-600 on white is 4.0:1) | `serat-highlight` |
| `` `code` `` | Mono at 0.85em (14.5px in body), `bg-surface-sunken`, `radius.sm`, 0.3em side padding, no border | `serat-code` |
| `[[Note]]`, resolved | `text-link`, 1px underline at 70% alpha, solid on hover | `serat-link-resolved` |
| `[[Note#Missing]]` | As resolved, with a dashed brass underline | `serat-link-subpath-missing` |
| `[[Nothing]]`, unresolved | `unresolved-link` (rust), dotted underline | `serat-link-unresolved` |
| `[text](https://...)` | As a resolved wikilink; the `(url)` shows only when the line is revealed, mono, `text-secondary` | `serat-md-link`, `serat-url` |

The underline is 70% alpha in both themes (60% fell under 3:1 on the highlight and selection fills; 70% measures at least 3.16:1 on every ground a link sits on). The quote rule is `rule-quote` (`neutral.500` in light and dark). The missing-subpath underline is `accent-secondary` (`brass-700` in light, `brass.500` in dark). Ratios: `../theme-matrix.md`. Links keep a quiet underline at rest. This amends `components.md` section 3 and the external-link bullet above, which said "no underline at rest": indigo on ink body text measures 1.9:1, so colour alone cannot mark a link (WCAG 1.4.1; the accessibility baseline already says colour is never the only carrier).

#### Revealed markers

On a line the selection touches, the hidden characters come back as `serat-marker`: JetBrains Mono at 0.85em of the surrounding size, weight 400, `text-secondary` (`text-marker`, 8.3:1). Inside a heading the marker scales to the heading (H1 0.5em, H2 0.55, H3 0.65, H4 0.8, H5 and H6 0.85), so a revealed `#` is not 34px mono. Same frame, no transition. Standard markers get the class from the highlighter (`processingInstruction`); the custom ones (`[[`, `]]`, `![[`, `==`, `[^`) get it from the reveal plugin when it declines to hide them.

#### Block level

| Block | Treatment | Class |
|---|---|---|
| Blockquote | 2px `rule-quote` (`neutral.500`; 5.13:1 light, 3.44:1 dark on `bg-surface`) left rule, 16px (`space.5`) indent, `text-secondary`; not italic, because italic is reserved for emphasis. `>` hidden unless revealed. Nesting beyond one level looks the same in P1 | `serat-quote` |
| Bullet list | Marker `-`, `*` or `+` renders as a bullet glyph in `text-secondary` in a 1.5em column; one 1.5em indent per level; wrapped lines hang under the item text. The raw leading indent is hidden when not revealed, otherwise it would double the padding. Today `ListMark` is hidden outright, which makes bullets vanish: the reveal plugin must replace it with the glyph instead | `serat-li`, `--serat-depth`, `serat-bullet` |
| Ordered list | The numeral stays visible (it is information; the reveal plugin must not hide it), `text-secondary`, tabular figures, same column and indent | `serat-li`, `serat-list-number` |
| Fenced code | `mono-source` (14.5 / 24) on `bg-surface-sunken`, full column width, 16px side padding, no border. The fence lines stay as empty bands and are the block's top and bottom padding; the language shows in `micro` mono, `text-secondary` | `serat-code-line`, `serat-code-info` |
| Properties (YAML) | Raw, `mono-source`, `text-secondary` on `bg-surface-sunken`; never rendered, never hidden. Detection stops at 200 lines: an opening `---` with no closing `---` within the first 200 lines is not properties, so a stray rule cannot style a whole note | `serat-frontmatter` |
| Thematic break | Stays raw in P1: `---` in mono, `text-secondary`, letter-spaced. A drawn rule is a P2 widget | `serat-hr` |
| Tables, callouts, embeds | Block widgets own their markup. Table text is `body-serif-sm` (15 / 24); header cells are `ui` 600 with a `border-strong` underline, body rows a `border-hairline` underline, no vertical rules, no zebra. Callout title `ui-medium`, body `body-serif`. Images: `max-width: 100%`, `height: auto`, no radius | (widget) |

Block refs and inline fields (`^id`, `key:: value`) are `mono-source` in `text-secondary` (a field key declared by the note's type differs: `inline-fields.md`), not `text-tertiary` as `components.md` said: `text-tertiary` is 3.25:1 on `bg-surface`, and these are always visible because they are load-bearing.

#### Mode 2

Source pane: one monospace size (`mono-source`, 14.5 / 24), nothing hidden, nothing resized. Headings and `**bold**` weight 700, `*italic*` italic, markers and URLs `text-secondary`, links `text-link`, unresolved links `unresolved-link` dotted, code and highlights on their fills. No column limit; lines soft-wrap at the pane edge. The preview pane and embeds use `.serat-prose` in `live-preview.css`: the same scale, so a note reads the same in all three places.

#### Fonts

The three families are bundled with the app as self-hosted variable `woff2` (Source Serif 4 roman and italic, Bricolage Grotesque, JetBrains Mono), all under the SIL Open Font License. Nothing loads from a network (NFR-SEC-01). The editor mounts immediately and the faces are declared with `font-display: swap`; on `document.fonts` `loadingdone` the editor calls `view.requestMeasure()`. First paint is not held for fonts, because gating the mount on font loading would cost NFR-PRF-01; the swap is a one-time reflow, and `requestMeasure` corrects CodeMirror's line-height measurements afterwards. Fallbacks are the stacks in `tokens.json`.

**Acceptance (one vue-frontend-dev task, #104):**
1. `tokens.css` is installed and imported first; `grep -rn "var(--serat-" app/src` finds no name that `tokens.css` does not define; the P0 variables in `app/src/style.css` are replaced by `--serat-brand-*` or aliased to them. A unit test parses `tokens.json` and fails if a colour ramp or role value differs from `tokens.css`.
2. In the Mode 1 editor, H1 to H6 lines render at the sizes, family and weight in the heading table; body text is Source Serif 4 17 / 28; the average full line on the fixture note holds 66 to 80 characters. Met at `measure.editor` 72ch (task #162, real faces, 1400px viewport): full lines run 71 to 74 characters, average 72.4.
3. Bold, italic, strike, highlight, inline code, resolved, subpath-missing and unresolved links, quotes, bullet and ordered lists, fenced code and properties each match their table row. A fixture note containing every one is committed and screenshotted in the PR.
4. Revealed markers use `serat-marker` and appear in the same frame as the selection change, with no transition and no change to the line's text typeface.
5. List lines hang correctly: a wrapped continuation aligns with the item text within 1px at depth 0 to 3, revealed and not; bullets are visible when not revealed and ordered numerals are never hidden.
6. Links keep the underline at rest; unresolved links are dotted; no link state is carried by colour alone.
7. **Met (task #162).** The three families are bundled from the SIL OFL packages `@fontsource-variable/source-serif-4` 5.3.1, `@fontsource-variable/bricolage-grotesque` 5.3.0 and `@fontsource-variable/jetbrains-mono` 5.3.0 (dependencies; latin subset, weight axis only; each package's LICENSE beside its files in `node_modules`, OFL-1.1 allow-listed in `npm-deny.json`). `fonts.css` keeps `local()` first, then the bundled `url()` with `format("woff2")`; Vite emits the files under `webview/assets`, served from 'self' (the CSP is unchanged). Rendered with every non-local request aborted, the page requests no font off-origin and all four faces reach `loaded`; `requestMeasure` runs on late font load. Measured at a 1400px viewport on `live-preview-all.md` with the real faces: at the former 64ch the full wrapped lines of body text and list items ran 59 to 69 characters, average 61.8 (6 lines), below the 66-80 target. The same fixture at 68ch gives 63-73 (average 67.8), at 72ch 71-74 (72.4), at 76ch 73-80 (75.0). `measure.editor` is now 72ch (designer ruling), which gives 71-74, average 72.4.
8. The Mode 2 source pane and `.serat-prose` preview follow the Mode 2 paragraph; the editor root carries `serat-live` or `serat-source`, never both.
9. The new decorations are built from `view.visibleRanges` and not from the selection, except what the reveal plugin already does; the end-of-document keystroke scenario (architecture.md section 9.3) and the NFR-PRF-02 budget job still pass.
10. Contrast: every text and fill pair above measures at least 4.5:1 for text and 3:1 for the quote rule and link underline, checked once with a script and recorded in the PR; `text-tertiary` appears on no text needed to understand the note.
11. The inline themes in `links.ts` and `blockWidgets.ts` that duplicate these colours are removed or yield to `livePreview.css`; their fallback hex values are not edited to match.

### Large tables (#458; FR-EDT-02, FR-EDT-03, NFR-PRF-02, NFR-USE-01; ADR-0006)

A drawn table with more than 100 body rows draws only its header, the rows in view and a few beyond each edge; blank spacers hold the room of the others. A table of 100 rows or fewer is drawn whole, as now. It looks the same either way: no scroll box of its own, no fixed row height, no note that rows are left out. Cells wrap. The count is taken each time the table is drawn. While the caret or a selection touches it, it is source, so it never changes form under the person who is editing it. This is for tables of the live preview that are blocks of their own; a table inside a callout is drawn as it is today.

- **Column widths** do not change while scrolling. They are set when the table is drawn, from the header and the cell with the longest shown text in each column, and then held. They are set again only when the editor's width changes or a font loads. A row that cannot be drawn shows the source of its cells. A longer unbroken word further down breaks inside its column.
- **Heights** of rows not yet drawn are estimated from those drawn, and a measured height is kept. **The text being read does not move:** when an estimate is corrected above the first whole row in view, or above the caret's line below the table, the scroll position takes up the difference in the same frame. The scroll bar's thumb may change size or creep as the estimates are corrected. Dragging it anywhere shows the rows there, blank for a frame at most.
- **Selecting and copying lose nothing.** A selection that touches any line of the table shows the whole table as source (the reveal rule), by mouse or keyboard, Select all included, and what is copied is the source. There is no selection of drawn rows to keep.
- **Screen readers** get `aria-rowcount` on the table (all rows and the header) and `aria-rowindex` on each row drawn, with the header always drawn and the spacers `aria-hidden`. Reading by the screen reader's own cursor reaches only the rows drawn; this is accepted, because moving the caret into the table gives the whole of it as source.
- **Links** in rows not drawn are reached as every link is by keyboard: the caret in its source, then `⌘` `↵`. The row that holds focus stays drawn, and `Tab` from link to link scrolls the next rows in.
- **Find and print.** Serat has neither a find in the note nor printing. Vault search reads the index and finds the text as before. A find in the note, when built, searches the source, and going to a match shows the source there. A web view's own find reaches only what is drawn.
- **Split preview:** unchanged, every row. Its pane is not editable, and the cost measured is that of the editor's editable area.

**Done when,** with a 500-row formatted table: fewer than 60 rows are in the DOM; a key typed above it costs about what it does with a 40-row table; scrolling from either end moves no column edge and does not shift the row being read; a table of 100 rows is drawn whole and one of 101 is not.

## Following a link (#439, #440; FR-EDT-03, FR-EDT-02, FR-NAV-04, NFR-USE-01, NFR-USE-02; US-03, ADR-0008)

**Built** (#439, #440). A link is **drawn** when its markers are hidden: in live preview on a line the selection does not touch, and always in a widget (table, callout, query result) and in the split preview. A link is **raw** on a revealed line and in the source pane.

**The rule: what is drawn as a link opens on a click; raw text is text.** `⌘`-click (`Ctrl`+click elsewhere) opens in both. Web links and addresses written bare or in `<…>` follow the same rule.

### Mouse

| Gesture | Drawn link | Raw link |
|---|---|---|
| Click | Opens. The caret does not move and nothing is revealed | Places the caret |
| `⌘` / `Ctrl`+click | Opens | Opens. Elsewhere than on a link it keeps its editor meaning |
| `Shift` or `Alt`+click | Keeps its editor meaning (extends or adds a selection); never opens | The same |
| Middle click | Opens nothing (there are no tabs yet). In the editor the platform's own action stays, as it does now; in the preview and in widgets nothing happens | The same |
| Press and move more than 4px | Selects from the press point; never opens | Selects |
| Double click | The first click opens; the second is ignored, so it selects nothing in what has opened | Selects the word |
| Right click | The platform's menu, as now | The same |

- **Opens on release,** on the same link as the press, so a press that becomes a drag opens nothing. A click is never held back to see whether a second follows.
- **Reaching the raw text of a drawn link:** click anywhere else on its line, or past its end, or move the caret in with the keyboard. The line is then raw and the link is text.
- **During a composition** (an input method) a press on a link follows nothing. After it ends on a link in text the caret is on that line, so the line is raw and `Ctrl`+click (`⌘`-click) opens it; a link in a widget opens on the next click.
- **A link to nothing** is not opened: a plain click places the caret in it, which reveals it for correction, and the strip says so.
- **Table, callout:** a click on a link opens it; a click anywhere else in the widget reveals the source, as now, and the fold marker still folds. In a drawn cell or callout:
    - bold, italics, strikethrough, highlight and inline code are formatted as in a paragraph;
    - a link shows its text, a Markdown link to a note or file its label, and an embed that is no image its alias or else its target; each is followed as in a paragraph;
    - inside a link's label a link is text, so one click follows one link;
    - `[x]` and `[sic]` keep their brackets; a reference link shows its text;
    - an image, a footnote reference and block syntax stay as written; an escaped character is shown without its backslash;
    - in a table row the bar is written `\|`, and the backslash is no part of the name, the code, the highlight or the address.
- **Embedded notes** are not rendered yet, so `![[Note]]` is drawn and followed as a link. When they are rendered, a link inside one is resolved from that note, not from the note around it.
- **Query result:** as it is now (links open; a cell is focused and edited as `table-cell-edit.md` says). `⌘` / `Ctrl`+click on a link is the same as a click.
- **Split preview:** a click opens. Every other anchor does what it does now, nothing, except as *Web links* says.
- **Under the compare view** the links of the covered note do nothing.

### Pointer, underline, tooltip

- A drawn link has the pointer (`cursor: pointer`) and its underline goes solid on hover, as now. A raw link has the text cursor; **while `⌘` / `Ctrl` is held,** the raw link under the pointer gets the pointer and the solid underline. The held key is read from the pointer and key events and forgotten when the window loses focus.
- A missing heading or block keeps its dashed underline on hover, and a link to nothing its dotted one and the text cursor: hovering never makes a fault look sound.

| Link | Tooltip |
|---|---|
| A note or a file | Its path: `projects/Alpha.md`. With a heading or block: `projects/Alpha.md › Open risks` |
| A heading or block that is not there | `projects/Alpha.md has no heading “Risks”`, `… has no block “^abc”` |
| No such note | `No note named “Alpha”` (it no longer says `click to create`: creating from a link is not built) |
| A web address | `Opens in your browser: https://…` |
| A mail address | A box of its own, *A mail link's hint*, below |

A raw link that resolves adds a second line, `⌘-click to open` or `Ctrl+click to open`. Paths, headings and addresses are escaped as untrusted text.

### Where a link leads

| Target | What happens |
|---|---|
| A note | It opens in the editor, at its top |
| A heading or block | The note opens, the target is centred as a search hit is, with the caret at its start, and it is marked for a moment |
| A heading or block that is not there | The note opens at its top and the strip says `Alpha has no heading “Risks”` (or `no block “^abc”`) |
| The note already open, and `[[#Heading]]` | The buffer and its undo history stay. With unsaved text nothing is read; a clean note is compared with the file and takes what was changed outside. The caret moves to the target. Without a heading or block nothing moves and the strip says `this note is already open`; with one that is missing, nothing moves either |
| A PDF, an image or another file | The viewer pane, as from the tree, including its pane for a format it cannot show. A part after `#` is not read yet and draws no message |
| An online-only file | The online-only pane with `Download`, as from the tree. The heading or block is kept and applied when the file arrives |
| Nothing | `no note named “Alpha”` on the strip, as now. Nothing is created |
| A file, before the index is ready, with no answer | `files can be followed once the index is ready` (the answer then knows notes only, so "no note" could be untrue) |
| The request fails | `couldn't follow the link: the index didn't answer` |

**The arrival mark.** The heading line, or the block's lines, get the `bg-selected` ground with a 2px `accent-interactive` rail at the left for 1.5 s, then lose it at once; typing or a click removes it sooner. It does not fade, so there is nothing to reduce for reduced motion. It is a decoration: nothing in the note changes.

**Focus** goes to what opened: the editor with the caret at the target, the viewer, or the online-only pane. It goes there whether the link was clicked in the editor, the preview, a widget or a result. In split mode the preview then shows the new note at its top, or at the heading or block, which it finds by its text: the first match, as in the editor. Where it finds none it forgets the place, so that later typing scrolls nothing. A second follow before the first has arrived wins; the first moves nothing. There is no "go back" yet: the quick switcher's empty query lists recent notes.

**Unsaved text is saved first,** by the same path as a click in the tree. If it cannot be saved the note is not replaced and the not-saved line says `not opened: the current note has changes that could not be saved yet`. It gives the reason where a save has reported one. **Not built:** the save made by the open itself does not report its failure, from the tree as from a link.

### Web links

The gestures are those above. Nothing is fetched or checked before the person opens the link (NFR-SEC-01), and Serat never shows the page itself. How the system is asked to open it is architecture.md §9.3.

- **Seen before it is opened:** the tooltip on hover; in the editor, the raw line, where the address is text; and, while a web link in the preview or a widget has keyboard focus, `opens https://…` on the strip. What is shown is what is handed to the system, escaped as untrusted text; a long one is cut in the middle, keeping the scheme and host. A mail address is shown otherwise (*A mail link's hint*, below).
- **No confirmation step** and no message on success: the browser appearing is the answer.
- **It fails:** `couldn't open the link; copy its address from the note`. Said only when the system was asked to open an address and could not.
- **A reference link** (`[text][label]`) is not followed, in the editor or a widget; the split preview follows it. An address written in its text is a link of its own. `[text]()` leads nowhere. Whether a label is defined is decided line by line: a line `[label]: destination`, with at most a title after it, counts wherever it stands (in a code fence too, so `[sic]` can lose its brackets there); one with its destination on the next line does not count.
- **A Markdown link to a note** (`[text](Note.md)`) is not followed yet (#437). A click, or `⌘` `↵`, says `Markdown links to notes cannot be followed yet`, in the split preview as in the editor.
- **Any other scheme** (`file:`, `obsidian:` and the rest) is not opened: `Serat opens only web and email links`.
- **An address that cannot be read** gets the same sentence, in the editor, the preview and widgets alike: `http:evil.example` (no `//`), or one with a control character, written or decoded. Serat does not suggest copying it, since that would send the person to open what Serat would not.
- The note, its unsaved text and the focus are untouched.

### A mail link's hint (#440; FR-EDT-02, NFR-SEC-01, NFR-USE-01; T-09)

A note can come from someone else, so the person sees who the mail would go to before it is opened, **every address in full** (architecture.md §9.3, *What a mail link may carry*). The lines are made from the finished address, decoded for reading and escaped as untrusted text, never from the text in the note.

| Line | Shown |
|---|---|
| `Opens in your mail app` | Always. With more than one address in all: `Opens in your mail app, to 4 recipients` |
| `To:` | Always. The path's recipients and every `to`, in order, separated by `, `. With none: `To: none set` |
| `Cc:`, `Bcc:` | When set, all of them in full |
| `Subject:` | When set, cut after 60 characters with `…`. A repeated header has a line each |
| `Message:` | When set (`body`), line breaks and tabs as spaces, cut after 60 characters with `…` |

One recipient:

```
Opens in your mail app
To: ann@example.com
```

Several, with copies, a subject and a text:

```
Opens in your mail app, to 4 recipients
To: ann@example.com, ben@example.com
Cc: cy@example.com
Bcc: archive@other.example
Subject: Minutes of the budget meeting
Message: Hello all, here is what we agreed on Tuesday about the fig…
```

A long list:

```
Opens in your mail app, to 40 recipients                 (stays put)
To: p01@example.com, p02@example.com, p03@example.com,   ┐
p04@example.com, p05@example.com, p06@example.com,       │ scrolls
…                                                        ┘
```

- **Its own box, not the `title` tooltip.** A webview may shorten a long `title` and gives no way to scroll it. The box is the overlay recipe of components.md §5 in `typography.small`, at most 420px wide (or the window less 16px), placed by the link and inside the window. Addresses wrap (`overflow-wrap: anywhere`).
- **Height.** At most 320px, or 40% of the window if that is less. Past that the lines scroll under the first line, which stays put, so the count is always in view. Nothing is replaced by `and N more`.
- **When it shows.** While the pointer is on the link or on the box, and while the link has keyboard focus. In the editor's own text, also while `⌘` / `Ctrl` is held over a raw link. It takes no focus. `Esc` closes it, and so does leaving.
- **By keyboard,** with the link focused and the box overflowing, `↑` `↓` `PageUp` `PageDown` scroll the box. The strip's line is `opens your mail app` (`opens your mail app, to 4 recipients`): one line could not hold the addresses whole, and the box beside the link does.
- **Screen readers.** The box's lines, all of them, are the link's description.
- **A raw link's** box ends with `⌘-click to open` or `Ctrl+click to open`.

### By keyboard

`⌘` `↵` (`editor.follow-link`, also in the palette) with the caret in or beside a link opens it, drawn or not; elsewhere it does what it does now. Moving the caret onto a link reveals the line, so its address is readable first. `↵` opens a focused link in the preview, a result or a widget.

**`Tab` is not the guarantee.** Every link can be followed with the caret and `⌘` `↵`, which is what NFR-USE-01 asks. `Tab` reaching a link in the preview, a result or a widget is welcome where the webview does it, and is not tested on the three webviews.

**Screen readers.** A link in the preview, a result or a widget is a `link` named by its text, with the tooltip's words as its description, set when it is drawn and not only on hover or focus, so that a link to nothing or to a missing heading says so. In the editor's own text there is no link element: the caret reveals the line, and its source is what is read.

### States
| State | Presentation |
|---|---|
| Clean, focused | As above. The status strip says nothing about saving (*Saving and the status strip*, below). |
| Dirty (unsaved change) | The brass dot on the note's tree row (and its tab, once there are tabs). No strip text: this is the normal state of writing, not a warning. |
| Saving (async, off the keystroke path per §9.3; at least every 2 s while typing) | Nothing: no text, no spinner, no blocking. |
| Save refused (`StaleHash`) | See the dedicated subsection below — this row is intentionally short because the sequencing has enough rules (ADR-0016 §2) to need its own explanation, not a one-line status-table cell. |
| Link unresolved | Rust-coloured text with dotted underline (components.md §3); hovering shows a tooltip "No note named “X”" (*Following a link*, above). |
| Embed loading / embed depth-2 cycle | A cycle renders as a plain link, per architecture.md §9.3, with a small tooltip "embedded here would repeat itself." |
| Sidecar note open | A sidecar (`x.pdf.md`) is an **ordinary, fully editable note** — nothing distinguishes its editor state from any other note's (US-18/FR-BIN-02 treat it as real frontmatter someone edits directly, and the file-tree's "Edit metadata note" escape hatch would be pointless if this view refused input). There is no "read-only" state modelled here for it. |
| Genuinely non-writable content (e.g. a future read-only view, out of scope for these nine screens) | Where a view truly cannot accept edits, it **refuses input at the point of typing** — keystrokes simply don't insert, with a one-time tooltip explaining why on the first attempt — rather than accepting text into a buffer whose Save button is then disabled. Accepting typing that can never be saved is a worse lie than not accepting it. |

### A note shown as plain text (#398; NFR-REL-01, FR-EDT-02, NFR-USE-01)

When the editor cannot lay out a note, it shows the whole note as plain text. Typing and saving work. The note looks different, so it says why.

- **The line** is an item of its own in the status strip, not one of the passing messages, so nothing replaces it: `this note is shown as plain text; typing and saving work`, in `text-secondary`, with no dot, since nothing is lost or left to do. Below `layout.breakpoint-compact` it reads `plain text`. It is cut with an ellipsis like the other quiet facts, with the whole sentence in `title`. It is the same in live preview and in source mode.
- **No action.** Serat tries again by itself, after a pause in typing and when live preview is switched on, and never twice for the same text. A `Try again` button would do nothing for the text that just failed.
- **It goes** when a try succeeds, or when the pane shows another note. There is no success message and no `Dismiss`. A try that fails changes nothing on screen. Coming back to the full layout keeps the selection, the undo history and the place of the caret line.
- **One block or paragraph that cannot be drawn** stays as its source text. There is no line and nothing is said: the rest of the note is as usual, and the text is all there.
- **Screen readers.** The line's own always-mounted `role="status"` node says `This note is shown as plain text. Typing and saving work.` once each time the note is opened, however many tries follow, and also if it recovers and fails again. Recovery is silent. The line is text, not a button, and is not a tab stop.

### Saving and the status strip (#374; NFR-REL-01, US-07)

The editor saves at least every 2 s while the user types, so a success is not news. The strip has no `Saved`, `Unsaved` or `Saving…`; where the rest of this file names one, read "the dot stays" for `Unsaved` and "nothing" for the others.

| Event | Strip | Screen reader |
|---|---|---|
| A save succeeds, automatic or by command | No new message. Any "not saved" message still showing is removed; other messages stay | Nothing |
| The buffer becomes clean without a save (a conflict settled by taking the disk's text) | The same removal | Nothing |
| A save fails (`rejected`, an I/O error included) or is refused (`refused`) | The message, as today, again at each retry | `Not saved. The status bar says why.` once, politely, per failure episode |
| A save finds the file changed (`stale`) | The message, as today | Nothing added: a merge is silent, and the conflict notice announces itself. The save-blocked case is the exception (*The not-saved line*) |

- **"Not saved" messages** are the ones `onSaveOutcome` puts up for `stale`, `refused` and `rejected`, the "your unsaved text could not be saved" message after a note comes back, and `not opened: the current note has changes that could not be saved yet`. A theme, keybinding, link or "approximate location" message is left alone. They have their own place (*The not-saved line*, below), and `not opened` and "is back" are spoken as a failure is.
- **A failure episode** starts at the first failure and ends at the next success or clean buffer. Retries inside it announce nothing, whatever their error text says.
- **The live region** is its own visually hidden `role="status"` node, always mounted, emptied when the episode ends. The strip's message span is not made a live region.
- **The lasting sign is the dirty dot.** It shows while text is unsaved, so with no dot and no "not saved" message the open note's text is on disk. No new sign is added. Two gaps are left to P5 (NFR-USE-02): the dot is not seen with the tree hidden or the row scrolled away, and it has no accessible name. A failure does not depend on it, since the strip is always shown.

### The not-saved line (#374; FR-EDT-01, NFR-REL-01, NFR-USE-02)

One item in the status strip, after the messages and before the theme control, absent when there is nothing to say.

**Lines it holds,** in this order:

| Line | Ends |
|---|---|
| `last changes lost: <path> was not saved before its vault closed`, one per note of a closed vault that still held unwritten text once nothing was writing it any more: a save failed, never ran, or left newer typing behind | `Dismiss`, or Serat closing. No timer and no other event removes it |
| The failed save's message, the "is back" message, `not opened: …` | When the open note's text is safe, as above |

**While the save-blocked line shows** (`Not saved — file changed on disk` with `Compare`: the difference could not be asked for), this item leaves out the open note's stale line. There is no notice on the note for that line to point to, and the save-blocked line says the same and has the action. The item's other lines stay, and it is absent if it has none. `Not saved. The status bar says why.` is said once per failure episode, since no notice announces this case. **Not built:** the change is in the save path (`App.vue`).

The loss comes first in the sentence, so that cutting the end never hides it. It is not worded `not saved`, because nothing will retry it. It says "its vault closed" and not "the previous vault", which would be wrong after a second switch. The path follows the file-name rule of `search-panel.md`, *Hits in binaries*.

**In the strip** it is a text button: a 6px `accent-error` dot (decorative), the first line in `text-primary`, cut with an ellipsis, and `and N more` for the other lines, never cut. Below `layout.breakpoint-compact` the line is replaced by `Changes lost` if there is a loss and `Not saved` if not, followed by the same `and N more`.

**The panel.** The button (`aria-expanded`) opens a non-modal panel, built as the extraction panel is (components.md §5 chrome, `Esc`, focus leaving or a press outside closes it, spanning the window below the compact width). Every line is there in full, wrapping (`overflow-wrap: anywhere`) and selectable. Under the loss lines is one `Dismiss` button, secondary, at least 24px high; it removes all loss lines. If other lines are left, focus moves to the item's button. If nothing is left, the panel and the item go and focus moves to the editor, or to the workspace when no note is open, never to `<body>`. The panel never opens by itself and has no scroll limit but the window's.

**When the strip is crowded** it wraps, and this item is cut by ellipsis down to 14em while `and N more` is never cut (`index-state-copy.md`, *The strip when crowded*).

**Keyboard and screen reader.** `Tab` reaches the button in the strip's order, `Enter` or `Space` opens the panel, `Tab` goes to `Dismiss`. The button's accessible name is its visible text, and its description (`aria-describedby`) is every line in full; `title` has the same, one line each, for the mouse. The dot is `aria-hidden`.

**Speech.** A failure episode says `Not saved. The status bar says why.` once. **Each new loss is spoken,** also after an earlier one, and names the note: the live region's text is the new loss line itself. The two live regions stay separate and always mounted.

### The reason words (#374; FR-EDT-01, NFR-REL-01, NFR-USE-02)

A failure says why in Serat's words, chosen by the error's kind. No error object is printed. The line is `not saved: <reason>`; a refusal is `the save was refused; nothing was written: <reason>`.

| Error kind | Reason after `not saved:` |
|---|---|
| `io` | `the system would not write the file` |
| `vault_not_found` | `no vault is open` |
| `path_escapes_vault` | `this path is not allowed in the vault` |
| `not_local` | `the note is stored online only` |
| `not_found` | `the note is no longer there` |
| `not_writable` (the target is not a `.md` file) | `Serat does not write this kind of file` |
| `not_utf8` | `the file is not UTF-8 text` |
| `stale_hash` | `the file changed on disk`. The usual stale line is unchanged |
| `invalid_patch`, `malformed_hash` | `Serat could not prepare the save` |
| Anything else | `an unexpected error` |

**The system's own message** is never the reason: it can be in another language, is technical and can carry a full path. It is kept, because it is what tells a full disk from a refused permission. For `io` only, the panel shows it under the failure's line as `System message: <message>`, in `text-secondary`, unaltered apart from the file-name rule of `search-panel.md`, inside `<bdi>`, wrapping and selectable. No line when the message is empty. It is not in the strip, the item's `title` or description, or the live region. It goes when the failure's line goes.

**Messages outside the save** take their words from the same table. **Not built; a later change.**

| Message | `io` | `vault_not_found` |
|---|---|---|
| `could not open <path>: <reason>` | `the system would not read the file` | `no vault is open` |
| `<path> could not be read again (<reason>): the text shown is what was last read` | `the system would not read the file` | `no vault is open` |
| `could not open the vault: <reason>` | `Serat could not start its background work` | `the folder is missing or cannot be read` |

Other kinds read as in the first table, and anything else is `an unexpected error`. `<path>` follows the file-name rule. For `io`, the message's `title` is its text, then `System message: <message>` on a second line. `title` reaches the mouse only; a way to it by keyboard is not designed here. The lines `<path> is online only now` and `<path> is not UTF-8 text now` are unchanged, and so is the download offer for `not_local` on opening.

### Save refused (`StaleHash`) — the sequencing, restated from ADR-0016 §2, and why it can't hang

A `StaleHash` refusal is never followed by a blind retry or an indefinite "waiting" state. ADR-0016 §2 gives the front end exactly four rules for ordering a save against an `ExternalChange`, and the UI is built to make all four observable rather than silent:

1. **An `ExternalChange` is applied only when its `base_hash` equals the buffer's current base hash.** One that doesn't match — because something else has since happened to the buffer or the file — is not applied.
2. **While a save is in flight, an arriving `ExternalChange` is held, not applied.** When the save resolves, the held change is applied if its `base_hash` now matches the (possibly just-updated) base, and dropped otherwise. A save is therefore never overtaken by a reconciliation mid-flight.
3. **Any other mismatch drops the change and calls `request_external_diff(path, base_hash)`** — the front end asks explicitly for a fresh diff against its current base rather than waiting for a watcher event that may not arrive in the shape it needs.
4. **After a `StaleHash` refusal specifically, the front end requests the diff (rule 3) unless the explaining `ExternalChange` was already applied** (i.e. rule 1 already resolved it via the watcher's own event, which can arrive first). Either way, something is always actively pursued — there is no path where the front end is simply idle, waiting on nothing, after a refusal.

**What this looks like on screen**, because "the front end requests a diff" is not itself a user-visible state:

| Moment | Status strip / editor presentation |
|---|---|
| The instant a save is refused | Save state reads **`Unsaved`** — the same token as ordinary dirty-buffer text (`text-secondary`, no alarm colour). It never reads `Saving…` (the save has already resolved, as a refusal) and never `Saved` (nothing was written). This is deliberately the *least* alarming truthful state: a refused save is not yet known to be a conflict, only known to be not-yet-saved. |
| The diff arrives and resolves to a clean-buffer or dirty-disjoint outcome | Same as an ordinary external change: **`Updated externally`** for 3s in the status strip, then back to the normal save state (`external-change-notice.md`'s outcome table). This is the common case and resolves within one round trip, typically well under a second. |
| The diff arrives and resolves to an overlap | The full conflict notice appears (`external-change-notice.md`) — this *is* the visible resolution of the refusal; nothing about the refusal itself needed a separate error state, because the notice explains it. |
| **`request_external_diff` returns nothing (disk already equals the current base) *and* the save still can't be assumed safe to blindly retry, or the request fails outright** (IPC error, note closed mid-flight, etc.) | A **persistent** status-strip line, `text-secondary`, replacing the ordinary save state until acknowledged: **"Not saved — file changed on disk"**, with a **Compare** action (opens the same read-only diff view `external-change-notice.md`'s Compare uses) so the user can see what's actually different before deciding what to do next. This is the one case that doesn't resolve itself in a round trip, and it is the state that keeps the flow from ever going quiet: if nothing else explains the refusal, this line says so instead of the UI simply sitting at `Unsaved` forever with no indication anything is wrong. |

No state in this sequence is a spinner or a toast that disappears before it's read — the `Unsaved` state persists until something resolves it, and the fallback line persists until the user acts on it (Compare, or a subsequent successful save).

- Source pane (left of the split, or full width in narrow layout): plain syntax-highlighted Markdown, `mono-source` throughout, no reveal/hide — nothing is ever hidden in this mode, which is the point of the fallback.
- Preview pane (right): the same `markdown-it`-rendered, sanitised output as embeds use (architecture.md §9.3, "the preview renderer, and what it may not do"), `body-serif`, read-only, scroll-synced via `data-line`.
- The two panes are separated by a draggable hairline divider (min 30% / max 70% split), remembered per window, not per note.
- Preview re-renders 150ms after the last keystroke, scheduled in idle time (§9.3) — this is deliberately *not* instant, and the spec calls that out so a reviewer doesn't read the 150ms lag as a bug.
- Switching between modes is instant (no reflow delay) and is itself a palette command (`Toggle live preview`) with a default binding — see `command-palette.md`. It is also exposed as a toolbar toggle icon at the top-right of the editor pane, because US-08's whole premise is "available when hybrid preview misbehaves," which argues for a control that doesn't depend on the palette working.

### A refused vault switch (#390; FR-EDT-01, FR-VLT-01, NFR-REL-01, NFR-USE-02)

architecture.md §3.1.1 item 6 rules that the vault is not changed unless the open note is saved, and that there is no "switch anyway". This confirms the behaviour and replaces the proposed sentence. It has no style of its own: it is a line in **the not-saved line** of #374 (`screens/editor.md` on that branch, *The not-saved line*), with that item's dot, panel and compact form, and it is built on it.

**While the switch waits.** The editor is read-only for up to 2 s and looks as before: no overlay, no spinner, no dimming, and the caret stays. Nothing changes the note: typing, *Insert link*, undo and the conflict notice's *Keep mine* and *Take theirs* do nothing. Only if the wait passes 500 ms does the strip's message say `Saving before switching vaults…`, once, in its own polite `role="status"` node, and it goes with the answer.

**When it is refused**, before the dialog or after it, the same line:

`vault not switched: <path> is not saved`

`<path>` follows the file-name rule of `search-panel.md`, *Hits in binaries*. The panel shows the line and, under it, what to do:

| Why | Under the line |
|---|---|
| The note could not be saved (read-only file, full disk, any other refused save, mixed line endings included) | `Serat could not save it. Fix the cause and save, or undo what you typed since it stopped saving, then open the vault again. If neither works, copy the text before closing Serat: closing discards it.` |
| It has a conflict with the file on disk | `Choose a version in the notice on the note, then open the vault again.` |
| It was deleted on disk, and nothing was typed | `It was deleted on disk. Save to recreate it, or open another note to leave it. Then open the vault again.` |
| It was deleted on disk, with typed text | `It was deleted on disk. Save to recreate it, then open the vault again. If it cannot be saved, copy the text before closing Serat: closing discards it.` |
| Its save is still running, or no other cause is known | `It is not saved yet. Wait a moment, then open the vault again.` |

- **The panel opens by itself here,** the one exception to #374's rule, because the user has just asked for something that did not happen. Focus moves to the panel (`role="dialog"`, `aria-modal="false"`, `tabindex="-1"`, named by the line and described by the text under it), which is how a screen reader hears it, at every attempt. `Esc` closes it and returns to the editor, which is writable with its text, selection and undo history.
- **The line goes** when the note's text is safe, or when a switch succeeds. There is no `Dismiss`. Closing the panel leaves the line in the strip.
- **If the slow save has finished by the time of the refusal,** nothing is unsaved and there is no line: the strip message says `vault not switched: saving took too long. It is saved now, so try again.`, announced by the same `role="status"` node.

**The way out** exists in every case, but it is not always a good one:

- A conflict, a passing write error, a slow save and a deleted note with nothing typed end inside Serat.
- A file that stays unwritable ends by putting the text back to what was last saved, which counts as saved and writes nothing.
- **A deleted note with typed text that cannot be recreated** has no way out that the panel can offer. The user copies the text and closes the window, which the ruling never blocks and which discards without asking.
- **Undo is not offered for that last case,** though it can work (read from the code at 53040f3, not run). Undoing back to exactly the last saved text leaves a buffer with nothing to save, and opening another note then leaves the deleted one. But a deleted note is not saved by the timers, so the dirty dot does not go to say when that point is reached, and undoing everything passes it if the note was saved since it was opened.

### States (split mode)
| State | Presentation |
|---|---|
| Normal | As above, both panes live. |
| Preview render fails (malformed sanitiser input, degenerate document) | Preview pane shows a plain-language message ("This note couldn't be rendered — the source is unaffected") in place of the broken render; source pane is completely unaffected and remains fully editable, which is the whole reason FR-EDT-10 exists. |
| Very large note (5,000+ lines) | Preview chunks its render (§9.3); a thin brass progress rule at the top of the preview pane only, never blocking the source pane. |

## Scrolling (both modes)

Ratified by architect from #42 (`task/p1-42-prf02-stalls` @ `be0724a`), which introduced both behaviours without a spec. Serves FR-EDT-01, NFR-PRF-02 · US-35. Design basis: architecture.md §9.3, *Headless observation: the end-of-document stall*.

- **The editor column owns the scroll. The page never scrolls.** `#app` is bounded to the window, so the title bar, the tab strip and the status strip stay in place at any note length. The editor scrolls inside CodeMirror's own scroller, and the tree and context panes each scroll themselves. A 5,000-line note never makes the window taller than the window. This is the fix for a real defect: the page used to grow to the note's height, the title bar and status strip scrolled away, and the file tree's virtual window rendered thousands of rows (architecture.md §9.3).
- **Scroll past end.** The last line can be scrolled up to the top of the editor, with empty space below it. Writing at the end of a note then happens at a comfortable eye height instead of against the bottom edge of the window. The empty space is not part of the document, and it is never saved.
- **Scroll margins around the caret: 24 px above, 48 px below.** When the caret moves or text is typed, the editor scrolls just enough to keep the caret line at least 24 px from the top edge and 48 px from the bottom edge. The caret line is therefore never flush with an edge, and the next line is always partly in view while writing. The bottom margin is the larger one because writing moves downward.
- **Why, in two parts.** The first is reading comfort, as above. The second is measured. On headless Chromium 153, typing with the caret line flush against the scroller's bottom edge stalled presentation for seconds, and these two behaviours together clear it. So they are **load-bearing for NFR-PRF-02's headless measurement, and not only a UX choice**. Removing either one, or changing a margin value, is a change to that measurement as well as to this screen. It needs the end-of-document scenario re-run and architecture.md §9.3 updated in the same change.
- **Ruling (#75): 48 px stays, as a named measured exception.** 24 px is `space.7`. 48 px is not on the `space` scale, which has 40 px (`space.9`) and 56 px (`space.10`), and it is deliberately not rounded to either. It is the figure that cleared the end-of-document stall (architecture.md §9.3, #42). Either neighbour would serve reading comfort equally well, so moving buys nothing and costs a harness run. It is recorded in `tokens.json` as `editor.scroll-margin-bottom` = 48 px, beside `editor.scroll-margin-top` = `space.7`. The constant that implements it is `EDITOR_SCROLL_MARGINS` in `app/src/editor/codemirrorSetup.ts`. **Changing the bottom margin to 40 or 56 is allowed only after a new end/strict harness run is archived and §9.3 is updated in the same change.**
- Scroll is never animated by these rules. They adjust the scroll position in the same frame as the edit that moved the caret (§9.3's frame budget), so a keystroke never waits on a scroll transition.

## A link that cannot be written (#436; FR-EDT-03, FR-NAV-04, NFR-USE-01, NFR-USE-02; US-03, ADR-0008)

Which links are refused is architecture.md §9.3, *Ruling (task #436)*. This is how it looks and what it says. **Built** (#436).

**The reason** is one short phrase, the same everywhere. It names the first thing that stands in the way.

| What stands in the way | Reason |
|---|---|
| `#`, `^`, `\|`, `[` or `]]` in the name (each by its own sign) | `# in the name`, `]] in the name` |
| The same in a folder that the link would have to name | `# in a folder's name` |
| A space at an end | `name starts with a space`, `name ends with a space`, `a folder's name starts with a space`, `a folder's name ends with a space` |
| A heading with `#`, `\|`, `[` or `]]` | `# in the heading` |
| A heading with `^` first, or `]` last | `heading starts with ^`, `heading ends with ]` |

**In the completion list** the entry keeps its place in the ranking.

```
│ C notes   projects/C notes.md      │
│ C# notes                           │
│ cannot be linked: # in the name    │
│ Cooking   Cooking.md               │
```

- **Told apart without colour** by its shape and its words: it has two lines, the name and then `cannot be linked: ` and the reason, where other entries have one. The second line starts under the name, is upright, and wraps (`white-space: normal`); it is never cut with an ellipsis, however narrow the list. It takes the place of the path or alias detail.
- **Colour** only repeats it: both lines are `text-secondary` (8.32 light, 7.60 dark on the list's ground). While the entry is selected it takes the list's selection colours like any other, so no grey sits on the selection fill.
- **Keyboard.** `↑` `↓` stop on it like on any entry, also when it is first and already selected. `↵` and a click write nothing, keep the typed text, add nothing to undo, close the list (it has to be closed by the code, since no edit closes it) and put the strip line below. `↵` adds no line break. Focus stays in the editor. **`Tab` does not accept a completion:** it is not bound, so it does what it does with no list open. (`inline-fields.md` gives it to the popup with `editor.completion-accept`, which is not built; when it is, this entry takes `Tab` as it takes `↵`.)
- **Screen readers.** The option's name is the note's name followed by the whole second line, so the reason is heard before anything is pressed. It is not `aria-disabled`: choosing it answers. The strip line is announced once, politely.
- **A heading** that cannot be linked is shown and chosen the same way, with its text as the first line.
- **An alias** that would break the link is left out of the link without a word; `[[Note]]` is written and the entry looks as any other.

**The strip line**, after choosing such an entry, pressing the chord or dropping a row: `“C# notes” cannot be linked: # in the name. Rename it outside Serat to link to it.` The quoted name is the file's, or the heading's text, escaped as untrusted text and cut at 40 characters with `…`. The second sentence is, by cause:

| Cause | Second sentence |
|---|---|
| The file's name | `Rename it outside Serat to link to it.` |
| A folder's name | `Rename the folder outside Serat to link to it.` |
| A heading | `Change the heading to link to it.` |

**When the index does not confirm the link.** Nothing is wrong in the text, but no form is confirmed. Which words apply depends on what came back:

| What came back | In the completion list | The strip line |
|---|---|---|
| The index answers, and the link would lead to a file that differs from this one only in capitals (`Q.md` beside `q.MD`) | Refused: `cannot be linked: only capitals differ from Q.md` | `“q.MD” cannot be linked: only capitals differ from “Q.md”. Rename one of them outside Serat to link to it.` |
| The index answers, and the link would lead to some other file | As any other entry | `“Alpha” was not linked: the link would lead to “projects/Alpha.md”. Try again.` |
| No answer: the request failed, or the index knows no such file yet | As any other entry | `“Alpha” was not linked: Serat could not check where the link would lead. Try again.` |

- **Capitals are lasting,** so that entry is shown refused like the others, and `cannot be linked` is said. The other two may not be there next time: the entry is not shown as refused, and the line says `was not linked`. A failed request therefore does not turn every entry into a refusal.
- The other file's name, or its path where the name is the same, is escaped and cut as the first one is. The words hold also where only a folder's capitals differ.
- **A folder is blamed only on an answer.** With none, a file in a folder that has a `#` gets the last row's words, not the folder's.
- *Insert link*, the chord and a drop say the same lines. The tree's item is not greyed for any of them, since only the index can tell.

**Choosing an entry that is not yet confirmed.** The list closes at once, the typed text stays, and then Serat asks once more. Nothing is shown while it asks. When it is confirmed and the person has done nothing meanwhile, the link is written.

**When a line is shown: only for what the person did not do.**

| Between the choice and the answer | Link | Line |
|---|---|---|
| Nothing, and the check fails | Not written | The line of the table above |
| The person typed, moved the caret or selection, opened something else or covered the note | Not written | None, whatever the answer: they have moved on, and the text on screen shows that no link was made |
| The note was changed from outside (a merge from disk), and the person did nothing | Not written | If the check failed, its line. If it succeeded: `“Alpha” was not linked: the note changed meanwhile. Choose it again.` |

`outside Serat` stays only while `Rename` in Serat is greyed (`file-tree.md`); it goes when renaming is built.

## Keyboard map (both modes)

| Action | Default binding | Notes |
|---|---|---|
| Toggle live preview / split | `⌘` `⇧` `M` (Win/Linux: `Ctrl+Shift+M`) | Registered command, rebindable (FR-NAV-06). |
| Save now | `⌘` `S` | No-op if nothing dirty; otherwise triggers the same patch-save path the idle debounce uses (ADR-0016) — the command doesn't skip the hash check. |
| Insert link | `[` `[` then type | Opens switcher in link mode inline (§9.2/9.3); `Esc` cancels and leaves the typed `[[` as literal text. |
| Follow link under cursor | `⌘` `↵` (Enter) | Opens a wikilink's target, or says there is no note of that name. Opens a web or email address outside Serat. See *Following a link*. |
| Reveal/hide is not a keybinding | — | It follows the selection, by design (FR-EDT-02); there is no manual toggle, because a manual toggle would fight the automatic rule on the same line. |
| Move focus tree → editor → context pane | `⌘` `1` / `⌘` `2` / `⌘` `3` | Consistent with the palette-registered pane-focus commands. |
| Command palette | `⌘` `K` | See `command-palette.md`. |
| Quick switcher | `⌘` `O` | See `quick-switcher.md`. |

This table is a subset of the single authoritative binding set in `components.md` §7, which resolves every chord used across all nine P1 screens against every other.

## Responsive rules

- ≥ `breakpoint-narrow` (960px): three-pane layout as drawn.
- `breakpoint-compact`–`breakpoint-narrow` (720–960px): context pane collapses to a flyover, opened by the title bar's `Context` button over the editor, not beside it; tree stays docked.
- < `breakpoint-compact` (720px): tree also collapses to a flyover (the `Files` button); editor is the only persistent pane (focus, `Esc` and resizing: components.md, *Side panes in a small window*); split-preview mode stacks the two panes vertically instead of side-by-side (dragging a horizontal divider instead of vertical) because a sub-720px window has no width to spare for two side-by-side prose columns.
- Prose measure (72ch) never exceeds the available width; below it the measure shrinks with the pane rather than the type shrinking, down to `measure.prose-min-comfortable` (52ch), below which the app relies on the flyover behaviour above rather than compressing further.

## Accessibility

- The reveal rule is also keyboard-driven: moving the text cursor (not just the mouse) into a span reveals it, so a keyboard-only user gets the same editing surface a mouse user does — this is not a "hover to reveal" pattern, which would exclude keyboard use entirely.
- Rendered headings carry real heading semantics (`role="heading"` + `aria-level`) mirrored from the Markdown level, so the note's structure is available to a screen reader even though visual styling comes from the `ui` family rather than semantic HTML heading tags (CodeMirror's DOM is not semantic HTML by default).
- Split-preview's preview pane is `aria-live="off"` by default (a 150ms-debounced re-render firing a live region on every keystroke would be constant noise) with a manual "read preview" action for screen-reader users, registered in the palette.
- Focus never silently leaves the editor: opening the switcher, palette or a notice is an explicit focus move with a visible return path (`Esc`).
