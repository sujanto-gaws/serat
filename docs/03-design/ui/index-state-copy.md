# Copy brief: the index state in the status strip

Serves: NFR-REL-02, NFR-REL-01, FR-VLT-04 · US-07
Design basis: architecture.md §3.4 *What the user sees* and *Why the index can wait at `Opening`* (task #115), `contracts/ipc.rs` `IndexState` and `OpeningReason`, components.md §1 (status strip)
Owner of the words: **frontend-designer** (this brief sets what each message must say, not the final wording). Renderer: vue-frontend-dev, from the field, in `describeIndexState` (`app/src/stores/vault.ts`). Implementing task: **P1 #117**.

## Why this brief exists

Until #96, `Opening` lasted only the open check, 5–8 ms on a warm index, so "index: opening" was a flicker nobody read. Since #96, a vault re-opened while the previous session's index actor is still finishing a rebuild **stays at `Opening` until that actor exits**. On the 20,000-note vault that can be tens of seconds, and there is no progress count, because the old actor no longer reports. A bare "opening" for that long reads as hung. The contract now carries the reason, `IndexState::Opening { reason: "previous_index_still_closing" }`, and this brief sets what the user is told.

## Rules every message follows

- **Status strip only.** Not a modal, not a toast, not a spinner over content, and not a banner over the editor (architecture §9.1). The same slot the other index states use.
- **Editing is never in question.** The user can type, save and open notes throughout. The message must not suggest otherwise, and must not ask them to wait before working.
- **Say what is unavailable and why**, the same pattern as `Rebuilding`'s "search and queries are incomplete until this finishes".
- **No fake progress.** There is no count and no percentage for this state, so none is shown, and no animated bar that implies one. A static or subtly pulsing dot is the most that may move.
- **Neutral colour** (`text-secondary`). This is not a warning: nothing is wrong, and nothing is asked of the user.
- **No internal words** in the visible text: not "actor", "writer", "detached", "index.db", "lock".

## The states

| Wire value | When | Must convey | Suggested copy (frontend-designer may revise) |
|---|---|---|---|
| `{ kind: "opening" }` (no reason) | The open check is running. Normally milliseconds. | Nothing beyond "starting". It usually disappears before it is read. | `Opening index…` |
| `{ kind: "opening", reason: "previous_index_still_closing" }` | A re-open of a vault whose earlier session is still finishing its index (#96). Can last a whole rebuild. | (1) Search, backlinks and views are waiting. (2) Why: the previous session of this vault is still finishing. (3) It will continue by itself. (4) Editing works. | `Finishing the previous session's index — search will start when it's done` |
| `{ kind: "opening", reason: "index_held_by_another_process" }` | Another Serat session holds this vault's index lock (#154): a second window, a benchmark run still finishing, another open of the same vault in this process, or a lock a crashed process left that Windows has not yet released. The open retries every 2 s for up to 60 s (#155); after that the state becomes `Unavailable`. | (1) Search, backlinks and views are waiting. (2) Why: another Serat session is using this vault's index. (3) It will continue by itself when that session is done. (4) Editing works. | `Another Serat session is using this vault's index — search will start when it's free` |
| any other | As today | `Ready`, `Unavailable` unchanged; `Rebuilding`: see *Rebuilding: one line per reason* | Unchanged |

**Tooltip / accessible description** for the waiting state (on hover and as the status item's `aria-describedby`): `This vault was closed while its index was still being built. Serat finishes that first so two builds never write the same index. You can keep editing.`

**Tooltip / accessible description for `index_held_by_another_process`:** `Only one Serat session can update a vault's index at a time. Serat keeps trying for a while and tells you if it cannot get it. You can keep editing.` After the retry bound the state becomes `Unavailable`, whose message is the Rust side's and is shown as written.

**Announcement.** The strip's live region announces each waiting state once, politely, when it is entered. It also announces the following `Rebuilding`, `Ready` or `Unavailable` as usual. It does not re-announce while a state holds, and it does not announce the plain `Opening` that follows a cleared reason: that state lasts only until the open check's first state and would be noise.

## Rebuilding: one line per reason (#158)

`IndexState::Rebuilding` carries a `RebuildReason` (`contracts/ipc.rs`), and the strip has rendered it raw: `Rebuilding index (corrupt)`. That puts an internal word in visible text, against the rules above. "Corrupt" also alarms a user whose notes are untouched. The reason phrase below replaces the `Rebuilding index (<reason>)` prefix. The rest of the line stays as it is, ` — search and queries are incomplete until this finishes · <done>/<total>`: the progress count is the one number `Rebuilding` shows, and architecture §3.4 *What the user sees* calls for it. The table covers every member of `RebuildReason`. A member added to the contract gets a row here before it ships.

| Wire value (`reason`) | When (contract) | Visible reason phrase | Tooltip / accessible description |
|---|---|---|---|
| `no_index` | No index yet: a first open, or the user deleted `.serat/` (US-07) | `Building the index` | `This vault has no search index yet, so Serat is building one from your notes. Your notes are not changed. You can keep editing.` |
| `index_version` | The index was written by a different version of Serat (ADR-0002) | `Updating the index for this version of Serat` | `This version of Serat reads notes differently from the one that built the search index, so it is rebuilding the index from your notes. Your notes are not changed. You can keep editing.` |
| `interrupted` | A previous rebuild did not finish | `Completing an unfinished index rebuild` | `The last rebuild of the search index did not finish, so Serat is building it again from your notes. Your notes are not changed. You can keep editing.` |
| `vault_moved` | The index names a different vault: the folder moved, or `.serat/` was copied from another vault | `Rebuilding the index for this vault` | `The search index was made for this vault at another location, or copied from a different vault, so Serat is rebuilding it from your notes. Your notes are not changed. You can keep editing.` |
| `corrupt` | The index failed a check, at open or during the session (§3.4) | `Repairing the index` | `Serat found a problem in its search index, so it is rebuilding it from your notes. Your notes are not affected. You can keep editing.` |
| `user_requested` | The user ran the rebuild command from the palette | `Rebuilding the index, as you asked` | `Serat is rebuilding the search index from your notes, as you asked. Your notes are not changed. You can keep editing.` |
| any other (unknown to this build) | A member added after this build | `Rebuilding index` | `Serat is rebuilding the search index from your notes. Your notes are not changed. You can keep editing.` |

**Wording rules for this table.**
- **Each phrase says what is happening, not what went wrong.** No phrase uses "error", "failed" or "corrupt".
- **No phrase or tooltip contains a wire value**, including the ordinary English word "interrupted", so the acceptance check below can be literal.
- **Every tooltip ends with the same two sentences** about notes and editing (design goal 1, and the rule that editing is never in question).
- **`corrupt` says "not affected"** rather than "not changed", because the user's worry there is damage, not modification.

**With #157's fact.** When `index_check_problems` is present (a `corrupt` rebuild started by the post-unclean-open check, #69), the line reads `Repairing the index — search and queries are incomplete until this finishes · <done>/<total>`. The fact `Index check found problems` sits beside it with its own tooltip, and the line does not repeat it.

**Announcement.**
- **Entering `Rebuilding`** announces once, politely: `<reason phrase>. Search and queries are incomplete until it finishes. You can keep editing.` For example, `Repairing the index. Search and queries are incomplete until it finishes. You can keep editing.`
- **Progress events** (`done`/`total` moving) are silent.
- **A change of reason within `Rebuilding`** (one rebuild ends and another starts) is announced once, as an entry.
- **When #157's fact arrives in the same update**, the fact's utterance replaces this one, as #157's section rules, so that update makes exactly one announcement.
- **The `Ready` or `Unavailable` that ends an announced `Rebuilding`** is announced once, with its visible text, so a screen-reader user hears that the rebuild finished. A `Ready` that follows a `Rebuilding` that was never announced stays silent.

## Index check found problems (ratified, #157)

`IndexStatus.index_check_problems` is present only while a rebuild that the post-unclean-open integrity check started (#69, reason `corrupt`) is running, and is never zero. The strip shows **one quiet fact beside the `Rebuilding` text** while it is present and removes it when the field goes absent.

- **Visible text** (no number, no second "rebuilding": the `Rebuilding` line beside it already says so): `Index check found problems`
- **Tooltip / accessible description** (the count appears only here; `problem` when N is 1): `When Serat last closed unexpectedly, its check of the search index found N problems, so it is rebuilding the index from your notes. Your notes are not affected. You can keep editing.`
- **Announcement:** once, politely, in the same update that moves the strip to `Rebuilding`, as **one** utterance that replaces the `Rebuilding` announcement that update would otherwise queue: `Index check found problems. Rebuilding the index from your notes. You can keep editing.` Not repeated on progress events; nothing when the fact clears; the `Ready` or `Unavailable` that ends the rebuild is announced once, with its visible text.
- Neutral colour (`text-secondary`), no icon alarm, no modal, no action: the rebuild is already running and there is nothing for the user to do.

## Extraction off or unavailable (#294, renderer #261)

`IndexStatus.extraction` is `{ state: "on" | "off" | "unavailable", reason? }`. It is absent until the index is `Ready` and caught up, and with no vault open. For `on` and for an absent field the strip shows nothing. The other two are **one quiet fact** beside the index state, neutral colour, no modal. Its one action hides it (below); nothing starts, retries or configures extraction from here. Text already extracted stays searchable in both (ADR-0024 Amendment 3).

| Wire value | Visible text | Tooltip / accessible description |
|---|---|---|
| `off`, `confinement_unavailable` | `Extraction off: documents cannot be read safely on this system; cached documents stay searchable` | `Serat reads a document only inside a sandbox, and this system does not provide one. Your notes and files are not changed. You can keep editing.` |
| `unavailable`, `workers_missing` | `Extraction off: the document readers are not installed; cached documents stay searchable` | `The programs that read documents are not beside Serat. Reinstalling Serat restores them. Your notes and files are not changed. You can keep editing.` |
| `unavailable`, `start_failed` | `Extraction off: it could not start; cached documents stay searchable` | `Serat could not start reading documents. Opening the vault again tries again. Your notes and files are not changed. You can keep editing.` |
| any other reason | `Extraction off; cached documents stay searchable` | `Serat is not reading new documents. Your notes and files are not changed. You can keep editing.` |

**Announcement.** Once, politely, when the fact appears or its reason changes. Nothing when it goes, and nothing for a hidden fact.

**Panel.** The fact is a disclosure button (`aria-expanded`) opening a non-modal panel with the whole line, the description and the button `Hide until Serat closes`. `Esc`, focus leaving or a press outside closes it.

**Hide until Serat closes** (ratified, #306). The fact can stay for a whole session with nothing the user can do about it, on a system with no sandbox for instance, and the strip is one line. The action hides the fact for that state and reason only, until Serat closes, also across a vault re-open; a different reason shows again. Nothing is stored. If focus was on the fact, it goes where it goes when the refused-names count disappears, never to `<body>`.

**Panel position.** As every strip panel's (*The strip when crowded*).


## What the front end must not do

- Treat an unknown `reason` as an error. `OpeningReason` may gain members. Render an unknown reason as the plain `Opening index…`.
- Infer the reason from elapsed time ("still opening after 2 s, so it must be…"). The field is the only source.
- Offer a "Cancel" or "Rebuild now" action here. There is nothing safe for it to do: starting a second build is exactly what this wait prevents (ADR-0001).

## Acceptance (for P1 #117's front-end half)

- `describeIndexState({ kind: "opening" })` and `describeIndexState({ kind: "opening", reason: "previous_index_still_closing" })` return different text, and the second names neither an internal term nor a number.
- An `IndexState` with an unrecognised `reason` string renders as the plain opening text and does not throw.
- The transition from the waiting state to `Rebuilding` replaces the text without a modal or a layout shift.
- `describeIndexState({ kind: "opening", reason: "index_held_by_another_process" })` returns text different from both other opening states, and names neither an internal term nor a number.

## Acceptance (for #158)

- For every `RebuildReason` member in `contracts/ipc.rs`, `describeIndexState({ kind: "rebuilding", reason, done, total, walk_complete })` starts with that row's reason phrase. **No visible string, and no tooltip, contains any raw `RebuildReason` wire value** (`no_index`, `index_version`, `interrupted`, `vault_moved`, `corrupt`, `user_requested`). The test iterates the members, so a member added to the contract without a row fails it.
- An unrecognised `reason` renders `Rebuilding index` with the generic tooltip and does not throw.
- Entering `Rebuilding` makes one announcement with the reason phrase; progress events make none; a change of reason makes one. The `Ready` or `Unavailable` that ends an announced `Rebuilding` makes one more, with its visible text; after an unannounced `Rebuilding` a `Ready` makes none.
- `index_check_problems` present renders `Index check found problems` beside the `Rebuilding` text, with no digit and no second "rebuilding", and the count only in the tooltip; absent (or 0) renders nothing (#157). The update that brings the fact makes exactly one live-region announcement.

## The theme control (#264)

Serves: NFR-USE-03, NFR-USE-01, NFR-USE-02 · US-38. Basis: `theming-study.md` §2 and task 5, `theme-matrix.md`, components.md §1.

The strip's one setting among its facts. The palette command does the same thing.

### Placement

Left to right, which is also the DOM and Tab order:

| Order | Item | Alignment |
|---|---|---|
| 1 | Index state, then `Index check found problems` when present | Left |
| 2 | Extraction off or unavailable, when present and not hidden | Left |
| 3 | Refused-names count, when present | Left |
| 4 | `Updated externally` and `Not saved — file changed on disk` with `Compare`, when present | Left |
| 5 | Transient messages (the marks span) | Pushed right |
| 6 | Theme control | Right edge |

The control comes after the marks so that it stays in one place while messages appear and change. The strip aligns from the start with its existing gap, and the marks span takes the free space with `margin-left: auto`; `space-between` is removed, since it moves every item whenever one appears. A strip fact added later goes in the left group.

### Copy

| Stored mode | Page paints | Visible text | Accessible name and tooltip |
|---|---|---|---|
| System | light | `Theme: System (light)` | `Theme: System (light). Switch to Light` |
| System | dark | `Theme: System (dark)` | `Theme: System (dark). Switch to Light` |
| Light | light | `Theme: Light` | `Theme: Light. Switch to Dark` |
| Dark | dark | `Theme: Dark` | `Theme: Dark. Switch to System` |

System names what it resolved to, so that a step which changes no colour (Dark to System on a dark desktop) still visibly does something. Light and Dark need no parenthesis. An OS change while in System updates the parenthesis.

### Appearance

A text button, with no icon: the identity has no sun or moon glyph, and two glyphs cannot name three modes. It takes the refused-names count's treatment, with no border or fill at rest.

| State | Text | Other |
|---|---|---|
| Rest | `text-secondary` | None |
| Hover | `text-primary` | Underline |
| Focus visible | `text-primary` | Underline, and the focus ring in `border-focus` with its offset |
| Active (pressed) | `text-primary` | Underline, `surface-sunken` fill, `radius.sm` |

All pairs are in `theme-matrix.md` and pass in both themes. No transition. The hit target is at least 24px high, taken from padding cancelled by an equal negative margin, so the strip does not grow.

### Narrow windows

Below `layout.breakpoint-compact` (720px) the parenthesis goes: `Theme: System`. The accessible name and tooltip keep it. The rest is *The strip when crowded*.

### Keyboard and accessibility

- A native `<button type="button">`, in the strip's Tab order. `Enter` or `Space` moves to the next mode. Focus stays on the button.
- No default chord. The command is listed and bindable in the palette; run from there, focus returns to where it was.
- No `aria-pressed` (there are three states) and no `aria-haspopup` (nothing opens). The accessible name starts with the visible text and ends with the next mode.
- A separate, always-mounted, visually hidden `role="status"` node (polite, atomic) says the new visible text, with its parenthesis, once after each change the user makes from the strip or the palette. It is empty at start and is not written for the stored value loading or for an OS change.
- If the choice cannot be stored it still applies, and the marks read `theme not saved: it applies until Serat closes`.

### Linux: a desktop that overrides a forced theme

The control shows the mode the page paints. Forced Light or Dark comes from `data-theme` on the root, so a desktop theme change does not alter the page or the label. It can restyle the native window frame until the next theme change or restart (`theming-study.md` §2.2, task #253); the control does not report the frame, and there is no warning. In System, the parenthesis comes from the same `prefers-color-scheme` query that paints the page: if WebKitGTK does not follow the desktop, it says what is on screen, not what the desktop asked for.

### Acceptance

- The four rows of the copy table hold, and flipping the OS scheme in System mode changes the parenthesis without a restart.
- The control is the last element in the strip and the last Tab stop there.
- One user change makes one announcement; hydration and OS changes make none.
- Below 720px the visible text has no parenthesis and the accessible name still has it.

## The strip when crowded (#306, amended by #407)

Serves NFR-USE-01, FR-BIN-05, FR-VLT-12. It holds for every width and every set of facts, and it replaces the earlier rule that the strip stays one line. Where another section says how a fact gives way (the not-saved line of #374, for one), this section wins.

**The rule: the strip wraps.** A fact that opens a panel or acts is never hidden, cut to nothing or moved into a menu. When a line is full, the next fact starts a new line. There is no "more" button, no measuring and no priority list to keep.

| Kind of fact | Width |
|---|---|
| A button, a count, or a fact with a button: names not shown or left out, online only, settings and its `×`, `Try again`, `What to do`, `Compare` with its line, `Updated externally`, `Index check found problems`, the theme control, cursor position and word count when built | Its own text. Never shrinks |
| Index state (with `Search is off…` of #394 and the vault folder words of #399, which take its place) | Shrinks by ellipsis to 14em, or to its text if that is shorter |
| Extraction line | Shrinks by ellipsis to 10em |
| Not-saved line (#374) | Shrinks by ellipsis to 14em; `and N more` is never cut |
| Transient messages | Always present, also when empty; 12em at least, takes what is left of its line, ellipsis |

A fact wraps when it does not fit at the width in this table; spare room on a line then goes to the facts that were cut, up to their full text. Because the messages' room is always kept, a message that comes or goes never changes the strip's height. A fact wider than a whole line, in a very narrow window, is cut by ellipsis, never pushed outside it.

**Short forms,** below `layout.breakpoint-compact` only, as already ruled: `Theme: System`, `Left out` (both kinds, `screens/unread-notes.md`), `Search off` (#394), `Cannot save` (#399), `Not saved` or `Changes lost` (#374). No new one is added.

**Shape.** One line is 30px as today. Lines are 6px apart, so that the 24px hit targets of two lines do not overlap. The order is that of *Placement*, line by line, and is also the `Tab` order. The theme control stays at the right end of the last line. A wrapped strip takes its height from the editor. If it gains a line while the caret is on the last visible line, the developer checks that the next character or arrow key brings the caret back into view, which CodeMirror should do by itself; no editor code changes for this.

**Panels,** every one opened from the strip, at every width:

- Its bottom edge is 6px above the strip's top edge, whatever the strip's height. A panel never covers a line of the strip.
- At `layout.breakpoint-compact` and above it opens at its button's left edge. If that would take it within 8px of the window's right edge, it moves left until it does not. Its left edge is never less than 8px from the window's.
- Below the compact width it spans the window.
- Its top edge is never less than 8px from the window's: it is at most as tall as the room above the strip less 14px (the 6px gap and those 8px), or its own cap if that is lower, and it scrolls inside itself.
- It is placed again when the window or the strip changes size.

**Screen reader.** Nothing is announced when a fact is cut, wraps or takes its short form, and no live region's text depends on width. A cut fact keeps its full text as its accessible name. A fact in a short form is named by the short text it shows and described by the full one: its `title` gives both the tooltip and the description, and `aria-describedby` does where the two must differ; the theme control keeps its longer name.

**Developer timings move to the index state's `title`.** They leave the strip's text in every build. The tester of `docs/05-testing/paint-guard-real-window-runs.md`, *Mode B*, reads them in a release build, where nobody sees the console; unit tests in `app/src/startup.test.ts` read them from the store, and change with this.

- **Where:** the `title` of whatever stands in the index state's place, under its own text, one line each: the paint line, then `usable <n> ms`. They are kept apart from the messages, so no later message removes them, and they stay until the page is reloaded.
- **The paint line** is one of `painted <n> ms`, `painted <n> ms (retried <k>)`, `paint attempt <k> refused (frame gate), retrying: <error>` or `paint mark failed after <k> attempts: <error>`, the latest replacing the one before.
- **Nothing here is for the user.** A retry or a failure spoils the start-up measurement and changes nothing they can see or do, so none of it shows in the strip.
- **Not announced.** They are in no live region. The item's `aria-describedby` is always set, to its description or else to its own full text, so the `title` is never read as its description.

`saved <n> bytes` stays in the messages for now.

### Acceptance (#407)

*All of today's facts* means: index ready, extraction off (`confinement_unavailable`), 3 names not shown, 2 files online only, 2 invalid settings, `Updated externally`, the save-blocked line with `Compare`, a message longer than the window, theme System.

| Case | Width (px) | Facts | Must hold |
|---|---|---|---|
| 1 | 1280, 960, 720, 640, 400 | All of today's | Every button is at least 24px wide and high, inside the window, and is what a click at its centre hits. No two facts overlap |
| 2 | 1280, 720, 640 | All of today's | Each panel opens by click and by `Tab` then `Enter`; all of it is inside the window, its bottom 6px above the strip |
| 3 | 720 | All of today's | The extraction button is at least 10em wide; the settings panel's right edge is at most 712px |
| 4 | 1280 | Index ready, theme | One line, 30px |
| 5 | 720, 640 | All of today's; then the message set, changed and cleared | The strip's height does not change |
| 6 | 640 | All of today's | `Tab` visits the buttons line by line, left to right |
| 7 | 1280 to 640 and back | All of today's | No live region's text changes; an open panel stays inside the window |
| 8 | 720, 640 | Search off (#394), 2 online only, theme | At 720 `Try again` is in the strip; at 640 it is in the panel only, and the item reads `Search off` |
| 9 | 640 | Vault folder missing (#399), not saved (#374), names and notes left out (#402), 2 online only, theme | `Cannot save`, `Not saved` and `Left out` show in full, and each opens its panel |
| 10 | any | After start-up, with the paint mark taken; again with it refused | The strip's visible text holds no `painted`, `paint` or `usable` line. The index state's `title` holds `painted <n> ms` and `usable <n> ms`, or `paint mark failed`. No live region and no description holds them |

Cases 8 and 9 apply when those facts are built. A case is run in Chromium and in the WebKit engine.

## Settings problems (#263)

Serves: NFR-USE-03, FR-PLT-05 · US-29, US-38. Source: `BootInfo::settings_problems` (`contracts/ipc.rs`), read once at launch. Absent or empty renders nothing.

| Case | Visible text |
|---|---|
| One value replaced | `Settings: 1 value was invalid and replaced` |
| N values replaced | `Settings: N values were invalid and replaced` |
| Whole file unusable (`key` is empty) | `Settings: the file could not be used, so defaults are in effect` |

- **The line** is a text button in the strip's left group, after the refused-names count. It toggles an anchored, non-modal list, one row each: `<key>: <found> → <replaced_with>` (the whole-file row reads `settings file: <reason> → the defaults`). `found` is in the row, not a tooltip, so it is reachable without a pointer.
- **Under the list:** `Changing a setting, opening another vault or starting on a different note rewrites the settings file with the values in use. Serat keeps a copy of the old file beside it, as settings.toml.bad, when it can read it.`
- **The file:** restoring the remembered vault and note writes nothing. At load, a file with any problem is copied to `settings.toml.bad` (one, overwritten).
- **Dismiss:** a `×` button (accessible name `Dismiss settings notice`) removes the notice until Serat closes. Focus then goes where the refused-names panel sends it when its button is gone.
- **Keyboard:** native buttons in the strip's Tab order; `Escape` closes the list and returns focus to the line.
- **Announcement:** the visible line, once, politely, after launch.
- **Untrusted text:** keys and values come from a hand-edited file and are rendered as text, with control and bidi characters shown as escapes.
- **Appearance:** the refused-names count's treatment: `text-secondary` at rest, `text-primary` and underline on hover and focus; the list uses `surface-overlay`, `border-hairline`, `radius.md`, `elevation.overlay`. No alarm colour and no motion.

## Query blocks (#289)

Serves: FR-STR-07, FR-STR-10, NFR-PRF-05, NFR-USE-02 · US-11, US-12, US-13. Basis: `query-block.md`, ADR-0022 Amendment 1, ADR-0021 Amendment 1 §4, `contracts/ipc.rs` `QueryWarning` and `IpcError` (task #285). The words are shown in the block, not in the status strip. The rules above on internal words and fake progress apply here too.

**Numbers.** Row counts are exact, with `en-US` thousands separators. An estimate is "about", rounded to two significant figures with separators (`about 710,000`, `about 1,200,000`): `Intl.NumberFormat("en-US", { maximumSignificantDigits: 2 })`. `row` and `lookup` are singular at 1.

| Case | Wire value | Visible text |
|---|---|---|
| Loading | No answer yet | `Running query…` |
| Empty result | `rows` is empty | `No rows match this query.` |
| Truncated | `truncated`, N = rows received | `Showing the first N of at least N+1 rows. Narrow the query or add limit to choose which.` |
| Truncated and sorted by a header | The same, with a local sort | `Showing the first N of at least N+1 rows, sorted among those shown. Add sort to the query to sort them all.` |
| Costly query | warning `expensive` | ``This query is costly: about E index lookups. It still ran. Narrowing `from` to a type or folder makes it cheaper.`` |
| Query not run | error `expensive` | ``Not run: this query would take about E index lookups, which is too many. Narrow `from` to a type or folder, or stop sorting and filtering by a rollup.`` |
| Unresolved links, up to three | warning `unresolved-link` | `No note or file found for [[a]], [[b]], [[c]], so they matched nothing.` With one target: `so it matched nothing.` |
| Unresolved links, four or more | The same | `No note or file found for [[a]], [[b]], [[c]] +2, so they matched nothing.` |
| Compiler warning | warning `compiler` | The diagnostic's message, as written |
| Compile error, heading | error `sq_compile` | `This query has an error, so nothing ran.` or `This query has N errors, so nothing ran.` |
| Compile error, each | The same | The message, then `Line L, column C`, the quoted line, and the button `Edit query` |
| Types updating, rows kept | error `types_updating` | `Types are updating. These rows are from before the change.` |
| Types updating, no rows | The same | `Types are updating. The query runs again when the index changes.` |
| Index opening | `index_unavailable`, state `opening` | `Results are not ready yet.` then the strip's opening text for the reason |
| Index rebuilding | state `rebuilding` | The reason phrase of *Rebuilding: one line per reason*, then `. Results appear when it finishes.` No done or total |
| Index unavailable | state `unavailable` | `Results are unavailable: ` then the message as written |
| Index read failed | state `ready` | `The index could not be read. The query runs again when the index changes.` |
| Anything else | Any other rejection | `The query could not be run.` |

The wire `message` of `types_updating` is not shown: it is for a person but not normative, and names one type where several may be stale.

The word in code, `from`, is set in `--serat-font-mono` in the block.

**Acceptance (for #291).** No block text contains `ready ·`, a wire value of `IndexState` or `RebuildReason`, or a raw estimate with more than two significant figures. Four unresolved targets show three and `+1`.

## Online-only files

Serves: FR-VLT-12, NFR-USE-01 · US-43. Basis: ADR-0018 item 11, brief C and Amendment 1; `online-only-files.md`, components.md §1. Renderer: vue-frontend-dev. Ratified by task #304.

Nothing here appears where the platform gives no signal (Linux): the count is absent or zero and no file is marked. No string claims that a file is stored on this computer.

| Where | When | Copy |
|---|---|---|
| Tree row and switcher result | `local === false` | A cloud mark; the accessible name ends `, online only`; tooltip `Stored online only` |
| Status strip, beside names not shown | `not_local` above 0 | `1 file online only` / `N files online only` |
| Palette | Always listed | `Show files online only`; unavailable: `No online-only files to show` |
| List title | Panel open | `Files online only` |
| List sentence | Loaded | `1 file in your vault is stored online only. Serat downloads one only when you open it.` (`N files in your vault are …`); none: `No online-only files to show.` |
| List row | Per file | Path, size, `Open` |
| List pages | More than 500 | `Showing 1–500 of N`, `Previous`, `Next` |
| List, index not ready | `not_ready` | `The list is available when the index is ready.` and `Retry` |
| List, failed | Command error | `Couldn't load the list.` and `Retry` |
| Pane, waiting for the user | Restored note, cancelled, or still not local | `Stored online only` and `Download` |
| Pane, downloading | `hydrate` pending | `Downloading…`, a progress bar, `Cancel`, and `Cancel stops Serat waiting. Your sync app may still finish the download.` |
| Pane, size before bytes | Zero bytes, size known | `12.0 MiB to download` |
| Pane, amount | Bytes above 0 | `3.0 MiB of 12.0 MiB`, or `3.0 MiB downloaded` when the size is unknown |
| Pane, `io` | Download failed | `Couldn't download this file. Check your connection, then try again.` and `Retry` |
| Pane, `not_found` | File gone | `This file is no longer on disk.` |
| Pane, other error | Anything else | `This file couldn't be opened.` and `Retry` |
| Embed placeholder | Online only | `Stored online only` and `Download` |
| Embed placeholder, downloading | `hydrate` pending | `Downloading…`, the amount, `Cancel` |
| Embed placeholder, failed | Download failed | `Couldn't download.` and `Retry` |
| Embed button, accessible name | Per file | `Download NAME`, `Cancel download of NAME`, `Retry download of NAME` |
| Palette | Always listed | `Download online-only file`; unavailable: `No online-only file here` |
| Palette | Always listed | `Cancel download`; unavailable: `No download is running here` |

- The pane takes the editor's place. It is not a modal, and a finished download takes no focus.
- The bar is indeterminate while the byte count is zero or the size is unknown (`online-only-files.md`, *The progress line*).
- There is no "download all".
