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
| any other | As today | `Ready` unchanged; `Unavailable`: see *Index unavailable*; `Rebuilding`: see *Rebuilding: one line per reason* | Unchanged |

**Tooltip / accessible description** for the waiting state (on hover and as the status item's `aria-describedby`): `This vault was closed while its index was still being built. Serat finishes that first so two builds never write the same index. You can keep editing.`

**Tooltip / accessible description for `index_held_by_another_process`:** `Only one Serat session can update a vault's index at a time. Serat keeps trying for a while and tells you if it cannot get it. You can keep editing.` After the retry bound the state becomes `Unavailable` (see *Index unavailable*).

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

## Index unavailable (#394)

Serves: FR-VLT-04, NFR-REL-01, NFR-USE-02. Behaviour: architecture.md §3.4, *Trying an unavailable index again*. C-02: the index is a copy made from the notes, so losing it loses nothing of theirs.

**Built** (#394), except the query block's words, which are editor work and wait for the owner.

`IndexState::Unavailable` has several causes: another Serat session kept the index for the whole wait, another program holds an index file, the folder cannot be written or the disk is full, a rebuild failed, the index thread did not start. The wire carries only `message` and `path`, so the strip words them all alike and the panel gives the message. A message states the cause; it must not say the state lasts for the rest of the session, which *Try again* makes untrue.

While the vault folder cannot be used, *The vault folder cannot be used* (below) takes this section's place.

**In the strip** it takes the index state's place, in `text-secondary`, as one text button (`aria-expanded`): `Search is off; your notes are not affected`, then `What to do`, underlined. The first part is cut by ellipsis when room runs out; `What to do` is never cut. Next to it is a second button, `Try again`, styled as `Compare` is, at least 24px high and never cut: a try closes nothing and costs no work, so it is one press from the strip. The first button stays, because the usual cause must be cleared before a try can work. After a *Try again* that ended here, the first part is `Search is still off; your notes are not affected`.

**The panel** is a non-modal `role="dialog"` named by its heading, built as the other strip panels are (components.md §5 chrome; `Esc`, focus leaving or a press outside closes it). It never opens by itself, and opening it leaves focus on the button. In order:

| Part | Words |
|---|---|
| Heading, which names the panel | The strip's first part |
| Only after a failed *Try again* | `Tried again, and the index still could not be opened.` |
| Body | `Search, backlinks and query blocks are not working, because Serat could not open or build its index, a copy it makes from your notes.` |
| What to do | `Another program may be holding the index, such as a virus scanner, a backup tool or a second Serat. Close it, or check that the vault folder is there and can be written to, and that the disk has room. Then try again. If the details ask you to open the vault again, do that instead.` |
| The message, `text-secondary`, unaltered apart from the file-name rule of `screens/search-panel.md`, inside `<bdi>`, wrapping and selectable | `Details: <message>` |
| Secondary button, at least 24px high | `Try again` |

### Try again

It calls `retry_index` with the vault id, which starts the index again inside the open vault. Nothing is closed, so it works with unsaved text and during a conflict. It is never automatic and may be pressed any number of times.

- **Accepted.** The panel closes. The note, its text, undo history and scroll position stay. Focus stays where it is, unless it was on either `Try again` or in the panel: then it goes to the document (components.md, *Where the document is*), or to the workspace when nothing is open there, never to `<body>`.
- **While it runs.** From the press until the state leaves `Unavailable` or the call is rejected, the pressed button reads `Trying again…` and keeps focus; both `Try again` buttons are `aria-disabled`, the other keeping its words, and a further press does nothing. The index state then takes the item's place, with its ordinary opening and rebuilding words, so there is nothing left to press. No spinner, overlay or message of its own.
- **Fails again.** The item returns with the `still off` words and is announced again. The panel stays closed, because a try can take a minute and the user may be typing. A vault folder that has gone ends here too. The mark is forgotten when the index is `Ready` or another vault is opened.
- **Not accepted** (`VaultNotFound`: the vault has been closed or changed; or an error because the folder is not there, *The vault folder cannot be used*). No message is shown.

**Keyboard and screen reader.** `Tab` reaches the first button in the index state's place and then `Try again`. `Enter` or `Space` on the first opens the panel, where `Tab` goes to its `Try again` and `Esc` returns to the first button. While the panel's content overflows it, the panel is a tab stop of its own before `Try again` (`components.md`, #417), so that it can be scrolled. Palette command `Try the search index again` (`vault.retry-index`), no default binding, always listed. It does what the button does, and focus returns to where the palette was opened from. It is unavailable with `Search is not off` when the index is `Ready`, `The index is already being opened` while it is opening or rebuilding, and `Open a vault first` with no vault.

**Spoken.** Entering `Unavailable` is announced once, politely, with the strip's first part, whatever state came before. A press says `Trying the search index again.` The waiting and rebuilding announcements follow as usual, and the `Ready` that ends a try is announced once, with its visible text.

**Narrow.** Below `layout.breakpoint-compact` the item reads `Search off` alone, the button that opens the panel, and is never cut. The strip's `Try again` is not shown; the panel's is the one to press. The messages give way first. The panel spans the window.

**`Search off` is underlined,** as `What to do` is at wider widths: without it nothing shows that it can be pressed.

**Its description is the strip's words,** by `aria-describedby`, at every width; the developer timings stay in the `title` alone. Without it the `title` would become the description, and the timings would be read out.

### Panes and query blocks

Each takes its line from the index state as it is now, not from the reply it last had, so all three change at the press, whenever the state or the reason for `Opening` changes, and again when the try ends. The lines hold for any open, not only for a try.

| Index state | Search panel | Backlinks pane | Query block |
|---|---|---|---|
| `Unavailable` | `Search is off. See the status bar.` | `Backlinks are off. See the status bar.` | `Results are unavailable: search is off. See the status bar.` |
| `Opening` with `index_held_by_another_process` | `Waiting for another Serat session. See the status bar.` | The same as search | The same as search |
| `Opening` with `previous_index_still_closing` | `Waiting for the previous session to finish. See the status bar.` | The same as search | The same as search |
| `Opening` with no reason, `Rebuilding` | `Building the index — search available shortly` | `Building the index — backlinks available shortly.` | As under *Query blocks*, the rows for an index opening or rebuilding |
| `Ready` | The waiting query runs | The list is read again | The block runs again |

At `Ready` they refresh by themselves: no key, press or edit is needed. Results already on screen are replaced by the line, not kept beside it, and the last query runs again.

**With no note open** the backlinks pane shows its heading alone, in every index state: there is no note to have backlinks, and the strip says that the index is off.

**Focus is not lost with a list.** If it was on a result when the line replaced the results, it goes to the search field; on a backlink, to the backlinks pane itself, where `Cmd/Ctrl+3` puts it. It must not fall to `<body>`, where `Esc` no longer closes the search.

**Until the query block has its words** (editor work), it reads `Results are unavailable: <message>`. The panel's sentence stands: query blocks are not working, and the block says so in other words.

## Search is behind (#423)

Serves: FR-NAV-02, FR-VLT-04, NFR-USE-01, NFR-USE-02, NFR-REL-01. Behaviour: architecture.md §3.1.2, *A change the index cannot store*. The front end and serat-app are built (#423).

`IndexStatus::behind` says that the index has not taken in changes for 10 seconds, while its state is still `Ready`. Search, backlinks and queries answer, from what was stored before. The front end does not time anything itself to decide this.

**It can be one note.** A note whose "could not be read" row cannot be stored either (rule 2) is in no list and no count, so it alone sends `behind: other`, after the same 10 s, until it is stored or removed. The front end gets only the cause and cannot tell this from an index that takes nothing, so every word below is true of both. It names no note.

**In the strip** it takes the index state's place, since `index: ready` would read as all is well: one text button (`aria-expanded`) in `text-secondary`, `Search is behind`, then `What to do`, underlined. It is never cut. While a `not saved` line stands, and below `layout.breakpoint-compact`, it is `Search behind` alone, underlined: that is narrower than `index: ready` and its count, so the more important line is never cut further for search's sake. In every form it is described (`aria-describedby`) and titled by `Search may miss some changes`. There is no `Try again`: Serat tries by itself. A single note is tried again only when it changes, when Serat next compares the folder with the index, and when the vault is opened again, so waiting may not be enough. It says nothing about the notes being saved, which the strip cannot promise (below).

**The panel** is built as that of *Index unavailable* is, and never opens by itself. In order:

1. Heading, which names the panel: `Search may miss some changes`. Not "newest": a note that stays out is soon older than changes that search does have.
2. `Search, backlinks and query blocks still work, but may show a note as it was before, or leave it out. Serat could not put every change into its index, a copy it makes from your notes.`
3. The cause and what helps, from the table.
4. One line about the notes, from the second table.

| `behind` cause | Cause and what helps |
|---|---|
| `locked` | `Another program is using the index, such as a virus scanner, a backup tool or a second Serat. Close it if you can. Serat catches up by itself when the index is free.` |
| `disk_full` | `The disk is full. Make room, and Serat catches up by itself.` |
| `read_only` | `Serat cannot write to the .serat folder in your vault. Once it can be written to, Serat catches up by itself.` |
| `other`, and a cause the front end does not know | `This may be one note or every change. If this stays, open the vault again. If it comes back, search may go on missing that change.` |

| When | The line about the notes |
|---|---|
| No `not saved` line stands, cause `locked` or `other` | `This does not harm your notes: the index is only a copy of them.` |
| No `not saved` line stands, cause `disk_full` or `read_only` | `This does not harm the notes Serat has saved. Saving may fail too: if the status bar says a note is not saved, deal with that first.` |
| A `not saved` line stands (#374), whatever the cause | In `text-primary`, placed above item 2, after the `accent-error` dot of the strip's `not saved` line (`aria-hidden`): `A note is not saved. See to that first, in the status bar, and do not close Serat before it is saved.` No line about the saved notes is added |

A `not saved` line here is any line on the strip that says text is not saved and can still be: a failed save, `Not saved — file changed on disk`, a refused vault switch, a save that Serat is still waiting for (`… still saving <path>`, #441, from the moment its line is up), and a note that came back without its unsaved text. `Changes lost` does not count: nothing is left to save, and the saved notes are still safe.

**A save that is waited for (#441) is treated as any other `not saved` line,** although nothing has failed: the note is not on disk, and its line is long. The words are the same, `Search behind` in the strip and the `A note is not saved` sentence in the panel. Only the dot before that sentence follows the strip's: `unsaved-dot` (brass) while the wait is all the item holds and no save is blocked, `accent-error` otherwise. When the wait ends with the line gone (`Stay in this vault`, `Stay on this note`, or the save arriving), the ordinary words return at once, also if the save itself is still running: nothing on the strip then says that it is, and the panel's line about the notes says only what the index does.

| Window | Strip, with a wait up and `behind` |
|---|---|
| `layout.breakpoint-compact` (720px) and above | The wait's line, cut by ellipsis as any not-saved line, no further than beside `index: ready`; then `Search behind`, holding the width of the index state |
| Below it, down to 400px | `Still saving` (or `Not saved`, `Changes lost`, as the item says) and `Search behind`, both whole; the strip wraps if they do not fit on one line (*The strip when crowded*) |

The panel follows the strip while it is open: the `not saved` line coming or going changes this line, and a new cause changes item 3.

**Beside the other facts.**

- The `not saved` line (#374) is the more important one. It keeps its own place and words, is never narrower than with `index: ready` beside it, and nothing covers it. For that, while such a line stands the item keeps the width the index state would have, and gives way as it would, though `Search behind` is shorter: the state's text holds the place, not visible and `aria-hidden`. The empty space after the words is accepted. It is not part of the button.
- `Search is off` (#394) and the rebuilding and opening words never show with this: `behind` is sent only in `Ready`. While the vault folder cannot be used (#399), that section's words take the place and this is not shown. Until those words are built, `behind` is sent as it stands and a vault folder that is gone has no words of its own: when a held batch or a failed comparison has stood for 10 seconds the strip says `Search is behind`, with the cause the index has, and otherwise `index: ready`, as before #423. Nothing here advises a rebuild or closing Serat, and opening the vault again discards nothing, since a switch is refused while the open note is not saved. The front end cannot know that the folder is there, so no line says that the notes are safe, only that the index does them no harm.
- The count of notes Serat could not read (#402) and the other counts stay as they are. A note set aside is in that count and does not make search behind. The one exception is the note whose row cannot be stored (above): the count and the list do not have it, unless an older row with a reason stayed.
- In *The strip when crowded* it is a button: its own text, never shrinking, and it wraps like the others.

**In the search panel,** while `behind` is present, one `text-secondary` line stands above the results, and above `No matches`: `Some changes may be missing. See the status bar.` Results stay. Backlinks and query blocks get no line.

**Spoken,** politely. The line in the search panel is not a live region.

- `Search may miss some changes.` when the item comes on screen, unless it was spoken less than five minutes ago, so a lock that comes and goes does not talk over the writing. A change of cause is not spoken, and nothing is while the item stays.
- **A warning held back by the five minutes is spoken when they end,** once, if the item is still on screen and no warning is owed an answer, so that the last thing heard is not `Search has caught up.` while search is behind. The item going for any reason, or another opening of a vault, cancels it. Spoken this way it starts a new five minutes and is owed its answer like any other.
- `Search has caught up.` only when `behind` goes from a status of the same vault that is still `Ready`, with the item on screen, and the warning has been spoken and not yet answered by this line.
- **The state leaving `Ready`** (a rebuild after damage, say) drops the answer still owed: nothing is spoken for `behind`, then or later. That state has its own announcements. The five minutes still run.
- **Another opening of a vault,** the same one or another, forgets both the five minutes and the answer owed.
- **While the vault-folder words stand (#399)** nothing is spoken for `behind`, since the item is not there. If `behind` goes meanwhile, the answer is dropped. If it is still there when they leave, the item has come on screen again, under the first rule.

**When it clears,** the item becomes the ordinary index state again, and the search panel's line goes. There is no message on screen beyond that. Results already shown stay until the search runs again, as after any change.

**An open panel closes** whenever its item goes, whatever the reason: caught up, the state leaving `Ready`, the vault-folder words, another vault. If it had the focus, focus goes to the document (components.md, *Where the document is*: a viewer or the online-only pane counts, with or without a note), or to the workspace when nothing is open there, never to `<body>`. Focus elsewhere is not moved.

**Keyboard.** `Tab` reaches the button in the index state's place; `Enter` or `Space` opens the panel and `Esc` returns to the button. No palette command: there is nothing to do but read.

## The vault folder cannot be used (#399)

Serves: NFR-USE-02, NFR-REL-01, FR-VLT-04, FR-EDT-01. Behaviour: architecture.md §3.4, *When the vault folder goes away while the vault is open*. It is told by `IndexStatus.vault_folder`: `missing`, `not_answering` or `not_recognised`. All of this section is the second of the ruling's two cuts, except *With only the first cut* at its end. Nothing is built before the owner's answer (plan §8, D1).

**It comes first.** While `vault_folder` is set, its item takes the index state's place. `Search is off; your notes are not affected` must not show, and neither may its `Try again`, its `still off` words, `Index check found problems` or an index opening or rebuilding line. The extraction fact is hidden. The not-saved line of #374 (`screens/editor.md`, *The not-saved line*) keeps its own place beside it.

**In the strip** it is one text button (`aria-expanded`): a 6px `accent-error` dot (decorative), the words below in `text-primary`, then `What to do`, underlined.

| `vault_folder` | Strip words |
|---|---|
| `missing` | `Vault folder is not there; nothing can be saved` |
| `not_answering` | `Vault folder is not answering; nothing can be saved` |
| `not_recognised` | `Vault folder is not recognised; nothing can be saved` |

**The panel** is built as the one for an unavailable index, and never opens by itself. Its heading is the strip words. `<name>` is the last part of the vault folder's path, under the file-name rule of `screens/search-panel.md`, inside `<bdi>`. No full path and no `Details:` line.

| `vault_folder` | What happened | What to do |
|---|---|---|
| `missing` | `Serat cannot find the folder “<name>”. What you type stays in this window and is not on disk.` | `Reconnect the drive, or put the folder back where it was. Serat then carries on by itself and saves. Changes made elsewhere in a note are merged with yours. Serat asks you where both changed the same place, or where the file has gone back to an older text.` |
| `not_answering` | `The drive or network that holds “<name>” is not answering. What you type stays in this window and is not on disk.` | `Check the drive's cable or the network connection. Serat carries on by itself when the folder answers, and saves. Changes made elsewhere in a note are merged with yours. Serat asks you where both changed the same place, or where the file has gone back to an older text.` |
| `not_recognised` | `There is a folder where “<name>” was, but Serat cannot tell that it is this vault, so it reads and writes nothing in it. What you type stays in this window and is not on disk.` | `If your drive is not connected, connect it, and Serat carries on by itself.` Then *This is my vault*, below |

After the table, in every state, on its own line in `text-primary`: `Do not close Serat while something is not saved: closing discards it. To be safe, copy it to another app.`

`missing` and `not_answering` have no button. `not_recognised` has these, each secondary and at least 24px high:

| The open note | Buttons |
|---|---|
| None | `Open vault…`, which runs `vault.open` |
| Deleted before the folder went, with or without unsaved text | None. *This is my vault* has no note to check the folder with, and a switch is refused for a deleted note even when nothing was typed (#390). Of *This is my vault* below only the `Folder:` row shows, followed by `The open note was deleted before the folder went, so Serat has no note to check this folder with. Its text may be nowhere else: copy it to another app first. Then, if this folder is your vault, close Serat, start it again and open the vault.` |
| Saved | `This is my vault` and `Open vault…` |
| Not saved | `This is my vault`. A switch would be refused (#390) |

### This is my vault

It calls `accept_vault_folder` with the vault id, the number that came with `not_recognised` when these words were drawn, and the paths of the notes the page shows. Above the button, in the panel, in `text-primary`:

| Part | Words |
|---|---|
| Where to look, the one place a full path is shown | `Folder: <path of the vault folder>`, under the file-name rule, inside `<bdi>`, wrapping and selectable |
| What the press does | `If this folder is your vault, you can tell Serat so. Serat then saves here again, creates new notes here and rebuilds its search index here.` |
| The risk | `Serat cannot check this. If it is another drive, or a copy of your vault, your changes go there and not into your vault. If the open note has other text there, Serat asks you first and merges nothing by itself. Look in the folder first. If you are not sure, do not press: connect your drive, or copy your text to another app.` |

It is in the panel only, with no palette command and no key of its own, so that it is not pressed without these words in view. It never has the focus when the panel opens. There is no second confirmation.

- **While it runs** the button reads `Checking…`, is `aria-disabled` and keeps focus. A second press does nothing.
- **Accepted.** The folder counts as back (*The folder is back*, below). Each save still needs its base. An open note with other text in that folder is always shown as a conflict, with or without unsaved text, until it has been saved or reloaded there once.
- **Refused** (`NotFound`: the open note is not in that folder). The panel stays. This line comes above the buttons, is announced once, and goes when the panel closes: `Serat did not accept this folder: <path> is not in it. Nothing was written. Connect the right drive, or copy your text to another app. Then, if this folder is your vault, close Serat, start it again and open the vault.` `<path>` is the note's, under the file-name rule. The button can be pressed again.
- **Refused, with no note to look for** (`Io` with the cause `no_note_to_check`; rare, because the button is not shown then). The same place and manner: `Serat did not accept this folder: there is no note it can check the folder with. If a deleted note is still on your screen, its text may be nowhere else: copy it to another app first. Then close Serat, start it again and open the vault.`
- **Any other `Io`** is an ordinary disk error, not a judgement about the folder. In the same place: `Serat could not check this folder. You can press the button again.` and under it `System message: <message>`, in `text-secondary`, under the file-name rule, inside `<bdi>`, wrapping and selectable. As for a save, the system's message is never the reason.
- **Not carried out** (`false`: another folder is at the path since, or the vault has come back). If the state is still `not_recognised`, the panel stays, with this line above the buttons, announced once: `The folder has changed since you opened this panel. Nothing was done. Look in the folder again before you press.` Otherwise the item goes as under *The folder is back*.
- **`VaultNotFound`:** nothing on the page changes.

**The folder is back.** No words on screen: the item goes, the ordinary opening and rebuilding words return, and the not-saved line goes when the text is saved. An open panel closes, and focus that was in it goes to the editor, or to the workspace when no note is open. One thing is added for a screen reader, which hears nothing when an item disappears: `The vault folder is back.`, once, politely. It does not say that anything is saved.

**While it is away**

| Where | Words |
|---|---|
| The not-saved line, and a refusal | `not saved: the vault folder is not there`, `…is not answering`, `…is not recognised`. This reason replaces the one for the error's kind, whatever the kind, and no `System message:` line is shown |
| Search panel, backlinks pane, query block | The `Unavailable` lines under *Panes and query blocks*, unchanged: each only says that it is off and points to the status bar. Results already on screen are replaced |
| Opening or re-reading a note (#393) | `could not open <path>: the vault folder is not there`, and `<path> could not be read again (the vault folder is not there): the text shown is what was last read`, with the state's words |
| Creating a note or a folder | `Could not create the note: the vault folder is not there`, or `the folder`, with the state's words. The name prompt stays open with what was typed |

The tree keeps its last listing and is not greyed. The palette command `Try the search index again` is unavailable with `The vault folder cannot be used`.

**A press on `Try again` that comes before the status** is answered with an error. The button reads `Try again` once more, the `still off` mark is dropped and no message is shown. The folder's item replaces it when the status arrives, and takes the focus if the button had it.

**Keyboard, speech, narrow.** `Tab` reaches the button in the index state's place, `Enter` or `Space` opens the panel, `Esc` returns to the button. Entering a state, or moving from one to another, is announced once, politely, with the strip words. Below `layout.breakpoint-compact` the button reads `Cannot save` in all three states and is never cut; the panel spans the window. Above it the words are cut by ellipsis when room runs out, and `What to do` is never cut.

### With only the first cut

No note lands in the wrong place, apart from the cases that architecture §3.4, rule 1, names. There is no new screen: no folder item, panel or button. The strip's index item is what it was. The failures show in messages that exist, with `the vault folder is not there` as the message, or, when there is a folder but Serat cannot tell that it is this vault, `the vault folder is not recognised; reconnect your drive, or copy unsaved text to another app and start Serat again`. The table shows the first. (It does not say "open the vault again", because that is refused while text is unsaved, #390.)

| Failure | On screen with #374 built | Reads rightly? |
|---|---|---|
| A save | `not saved: the system would not write the file`, and in the panel `System message: the vault folder is not there` | No. The system did not refuse, and the reason is out of sight |
| A new note | `Could not create the note: the vault folder is not there` | Yes. No change |
| A new folder | `Could not create the folder: the vault folder is not there` | Yes. No change |
| Opening a note | `could not open <path>:` and the error as data, the message included | Only just. #393 replaces it |
| The `.gitignore` offer (`screens/gitignore-offer.md`, not built in the page yet) | `Couldn't write .gitignore — check the file isn't read-only` | No. With the cause, it reads `Couldn't write .gitignore: the vault folder is not there` |

**Proposed for the save, and needs the editor part** (the save path: `app/src/save`): when an `io` failure has the cause `vault_folder_missing` or `vault_folder_not_recognised` (`IpcError::Io.cause`, architecture §3.4, rule 5), the line is the one below, with no `System message:` line. The message's text is not compared. Without #374 the line prints the error as data, the message included, which #374 replaces.

| Cause | Line | In the not-saved line's panel, under it, in `text-primary` |
|---|---|---|
| `vault_folder_missing` | `not saved: the vault folder is not there` | `Reconnect the drive, or put the folder back where it was, and Serat saves by itself. Do not close Serat before then: closing discards what is not saved. If it is not coming back, copy your unsaved text to another app first.` |
| `vault_folder_not_recognised` | `not saved: the vault folder is not recognised` | `If your drive is not connected, connect it, and Serat saves by itself. If this folder is your vault, copy your unsaved text to another app, then close Serat, start it again and open the vault. Closing discards what is not saved.` |

This advice is for the first cut only. With the second, the line takes its reason from `vault_folder`, the advice is in the folder's panel, and none stands under the line.

## Extraction off or unavailable (#294, renderer #261)

`IndexStatus.extraction` is `{ state: "on" | "off" | "unavailable", reason?, detail? }` (`detail` with `off` only). It is absent until the index is `Ready` and caught up, and with no vault open. For `on` and for an absent field the strip shows nothing. The other two are **one quiet fact** beside the index state, neutral colour, no modal. Its one action hides it (below); nothing starts, retries or configures extraction from here. Text already extracted stays searchable in both (ADR-0024 Amendment 3).

| Wire value | Visible text | Tooltip / accessible description |
|---|---|---|
| `off`, `confinement_unavailable` | `Extraction off: documents cannot be read safely; cached documents stay searchable` | `Serat reads a document only inside a sandbox, and it has none to use here, so it is not reading new documents. Your documents stay listed in Files and are not changed. You can keep editing and searching your notes.` |
| `unavailable`, `workers_missing` | `Extraction off: the document readers are not installed; cached documents stay searchable` | `The programs that read documents are not beside Serat. Reinstalling Serat restores them. Your notes and files are not changed. You can keep editing.` |
| `unavailable`, `start_failed` | `Extraction off: it could not start; cached documents stay searchable` | `Serat could not start reading documents. Opening the vault again tries again. Your notes and files are not changed. You can keep editing.` |
| any other reason | `Extraction off; cached documents stay searchable` | `Serat is not reading new documents. Your notes and files are not changed. You can keep editing.` |

**One reason, several causes (`confinement_unavailable`).** The system may provide no sandbox, a service it needs may be stopped, or this version of Serat may not use one on this system yet (Windows, until a release reads documents there). The words above claim only what all of them share, that Serat has none to use here; they do not say the system has none, or that Serat tried to make one. The cause is the `detail`'s to say. The contract gains no reason. Documents are promised as listed and unchanged, not as searchable by name: content search holds their extracted text, so one that was never read is not found there.

**Detail (#386; ADR-0024 Amendment 9 §5 and §6; FR-BIN-05, NFR-SEC-03).** The cause, in the system's words or Serat's: for a stopped Windows service it names the service and says to start it. The front end never reads it to choose other copy, so the row above is true of every cause. When `detail` is present and not empty or only white space, whatever the reason, the panel shows, after the description:

```
  Extraction off: documents cannot be read safely; cached documents stay searchable
  Serat reads a document only inside a sandbox, and it has none to use here, …

  What was reported
  The Windows Defender Firewall service (mpssvc) is not running. Serat needs it
  to keep a document's reader off the network. Start it and open the vault again.

  Serat checks again when you open the vault.
  [ Hide until Serat closes ]
```

`What was reported` and the closing sentence are Serat's and appear only with a `detail`. With none, the panel is as before. Opening the vault again is what turns extraction back on; the panel has no button for it. The closing sentence asks for no repair, since some causes have none the person can make; a `detail` that has one says it.

- **Plain text.** Set as text, never as markup, and nothing in it becomes a link. Codes for hidden characters follow the prose rule of `screens/search-panel.md`, *Hits in binaries*, inside one `<bdi>`. Line breaks are kept.
- **Long text.** Up to 512 bytes, never cut again: it wraps (`overflow-wrap: anywhere`) and can be selected. The strip line and the tooltip never carry it.
- **Narrow windows and short ones.** The panel spans the window below `layout.breakpoint-compact`, as below. It is never taller than the window above the strip; past that it scrolls.
- **Screen readers.** The announcement and the button's description do not include it, so nothing long is read unasked. In the panel it follows the description in reading order, with `What was reported` as its group's name (`role="group"`, `aria-labelledby`). A change of `detail` alone updates the panel and announces nothing.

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
| A button, a count, or a fact with a button: names not shown or left out, online only, settings and its `×`, `Try again`, `What to do`, `Compare` with its line, `Updated externally`, `Index check found problems`, `Search is behind` (#423), the theme control, cursor position and word count when built | Its own text. Never shrinks |
| Index state (with `Search is off…` of #394 and the vault folder words of #399, which take its place) | Shrinks by ellipsis to 14em, or to its text if that is shorter |
| Extraction line | Shrinks by ellipsis to 10em |
| Not-saved line (#374) | Shrinks by ellipsis to 14em; `and N more` is never cut |
| Transient messages | Always present, also when empty; 12em at least, takes what is left of its line, ellipsis |

A fact wraps when it does not fit at the width in this table; spare room on a line then goes to the facts that were cut, up to their full text. Because the messages' room is always kept, a message that comes or goes never changes the strip's height. A fact wider than a whole line, in a very narrow window, is cut by ellipsis, never pushed outside it.

**Short forms,** below `layout.breakpoint-compact` only, as already ruled: `Theme: System`, `Left out` (both kinds, `screens/unread-notes.md`), `Search off` (#394), `Cannot save` (#399), `Not saved` or `Changes lost` (#374). #407 added none; #423 adds `Search behind`, which it also takes at any width while a `not saved` line stands.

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
| Index opening | `index_unavailable`, state `opening` | With no reason: `Results are not ready yet.` then the strip's opening text. With a reason: the line under *Panes and query blocks* |
| Index rebuilding | state `rebuilding` | The reason phrase of *Rebuilding: one line per reason*, then `. Results appear when it finishes.` No done or total |
| Index unavailable | state `unavailable` | `Results are unavailable: search is off. See the status bar.` |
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
