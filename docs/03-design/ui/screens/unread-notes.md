# What search leaves out: notes and documents Serat could not read (#402, #404, #432) and online-only files (#403)

Serves: US-05 ("never wonder whether something was missed"), FR-NAV-01, FR-NAV-02, FR-VLT-01, NFR-USE-01, NFR-USE-02, NFR-USE-03. ADR-0002 (the index is rebuilt, not migrated). Behaviour of the data: architecture.md §3.1.2, *Ruling (task #402)* and *Ruling (task #403)*. **Built** (#402, #403, #404), except the query line, which waits for the owner's answer (plan §8, D1), and the points marked *to change*.

## Search and online-only files (#403)

Serves US-05 and FR-VLT-12. This section is all a developer needs for it. It needs nothing from the backend: the count is `IndexStatus.not_local`, which the store already holds.

A search passes over what is inside a file stored online only, so the results say so.

| Count | Line | Button |
|---|---|---|
| 1 | `Search does not look inside 1 online-only file.` | `Show it` |
| N above 1 | `Search does not look inside N online-only files.` | `Show them` |
| 0 or absent | No line | |

**Place.** The last thing in the search panel's results, in `text-secondary`, wrapping: after the hits and `Load more`, or under the no-matches message, which keeps its words. The button is a text button in `text-primary`, underlined, with a target at least 24px high.

**When.** Only with the results of a search that ran, with hits or with none, a filtered search included. Not before a search has run, while one is running, when it failed, or while the panel says the index is off or being built. Not either when the backend refused the query (`too_many_property_terms`) or found nothing to search for (`nothing_to_search`, `unbalanced_quote`), although `SearchPanel.vue` shows those in its `results` view: no search ran. It follows the count as it changes, with no new search.

**The button** opens the online-only list, the panel of the strip's `N files online only` (`online-only-files.md`, *The list*). Focus moves to that panel, and `Esc` or `×` returns it to this button, or to the search field if the button has gone. If the search panel itself has closed, it goes to the strip button, or by the strip's existing fallback if that has gone too. Opened from the strip or the palette, the list returns focus as it does today.

**Screen reader.** The button's name is its visible text and its description (`aria-describedby`) is the sentence. The line has no announcement of its own.

**With the line for notes Serat could not read** (*In the search panel*, below), both show, each on its own line with its own button, that one first. The two counts are never added.

**Photos and videos** are in the count. Search never looks inside them, stored online or not, so the sentence stays true; someone with many online-only photos sees it under every search. This is accepted, and the count is not filtered.

**Linux.** The count is always zero or absent there (A-09), so the line never shows. Nothing is added to say so.

**Where.** `SearchPanel.vue`, which takes the count and asks its host to open the list; `App.vue`; `NotLocalFiles.vue`, for the focus return. Nothing in `app/src/editor`.

## Notes Serat could not read (#402, #404)

Such a note is rare. The index keeps it by name only: it is in the tree and the switcher, and search, backlinks and queries do not know what is in it (task #58; task #400 adds a parser that fails outright). A note the disk refuses, and that the index has no row for, is kept the same way (task #404). Nothing says so today.

| Reason | When | Words on the row | `Open` |
|---|---|---|---|
| `parser_failed` | Serat's parser failed on the text | `Serat failed to read it. This is a fault in Serat, not in your note.` | Yes. It opens and saves as usual |
| `not_utf8` | The bytes are not UTF-8 | `It is not UTF-8 text, so Serat cannot open it either. Save it as UTF-8 in another app.` | No |
| `not_readable` | The disk refused: no permission, a lock held by another program, or a disk error | `The disk did not let Serat read it. It may open now. It can stay listed until the file changes or the vault is opened again.` | Yes. It may work by now |
| Any other | Fallback only | `Serat could not read it.` | Yes |

The reasons are a closed set of three. The last row is only what the page shows if it is ever handed a value it does not know; a new reason comes with a new index version and gets a row of its own first. A file caught while another program is writing it can read as `not_utf8` for a moment, so the item may show briefly and be announced; this is accepted, as `build_op` accepts that state.

## What is not covered

No count on this page is the number of things search misses, and no sentence may say that it is, or that everything else is searched.

- **A note that was read before and cannot be read now** keeps its older text. Search, backlinks and queries have that text, the note is in no list, and nothing says so.
- **A note that cannot be read and is created or renamed while the vault is open** is in no list until Serat next walks the folder or the vault.
- **A binary that cannot be read** has no row and is in no list.
- **A file whose text is not extracted yet** is not counted. One Serat has given up on is listed (*Documents Serat could not read*, #432).
- **Online-only files** have their own count and line (above).

A note with bad frontmatter is not listed either: its body is indexed.

## One strip item, shared with names not shown

No new item. Notes join *Names not shown* (`file-tree.md`): the same button, dot, place and panel. The online-only count is not joined: it is an ordinary state, can be large, and would hide one faulty note among hundreds.

**With refused names alone, nothing changes,** in words or behaviour: the button, panel title, rows, footer, empty-state line, announcement, palette command and its reasons are as `file-tree.md` has them, and no line is added to search.

**Only the unread count depends on `Ready`.** The names count and its list are filled in every index state and stay as they are. An absent unread count means not counted: it adds nothing to the button, and it is never described as none.

| Known to be above zero | Button text | Panel title |
|---|---|---|
| Names only | `N names not shown`, as today | `Names not shown`, as today |
| Unread notes only | `1 note not read`, `N notes not read` | `Notes Serat could not read` |
| Both | `N names, N notes left out`, each with its singular | `Left out` |
| Neither | No button | See *The panel* |

A name may be a folder holding many notes, so the two counts are never added and neither is called files. At the names cap the button reads `1000+ names, N notes left out`, spoken `1000 or more`. The live region says the button text, coalesced as today, **only when a count differs from the last one known** in this vault. An unread count going absent, or coming back with the same number, is not a change: the region's text is left as it was and nothing is spoken, though the button's text loses or regains its notes half (`Search is off` is heard alone).

**Narrow windows.** The item never shrinks. Below `layout.breakpoint-compact`, with both kinds, it reads `Left out`, and the full button text is its `title`, which is also its accessible description, so it needs no `aria-describedby`. With one kind the text is as above.

## The panel

With both kinds there are two sections, each with a heading (`ui-medium`), notes first because something can be done about them. With one kind there is no section heading.

| Part, notes | Words |
|---|---|
| Section heading | `Not read` |
| Sentence | `Serat could not read the text in this note. Search, backlinks and queries may miss it. It is in the file tree. Reading it changed nothing.` For more than one: `…the text in N notes. Search, backlinks and queries may miss them. They are in the file tree. Reading them changed nothing.` |
| Row | The path (`mono`, `small`, wrapping, never cut), the reason (`ui`, `small`, `text-secondary`), and a secondary button `Open`, at least 24px high, named `Open <path>` |
| Footer | `A note leaves this list when Serat has read it.` |

The names section is as `file-tree.md` has it, its heading `Not shown`. Paths follow its untrusted-text rule. Rows are in path order, paged as the online-only list is. Each section loads and fails on its own.

**Loading and failure, notes.** No loading line, as the online-only list has none. A first load that fails shows `Couldn't load the list.` with `Retry`. **A later load that fails** keeps the rows, under `Couldn't refresh the list. It may be out of date.` with `Retry`, the names section's words: "couldn't load" over a loaded list contradicts it. *To change:* the build says `Couldn't load the list.` for both.

**Scrolling.** While the panel has a notes part, the whole panel scrolls under its fixed heading row, at every height, and neither list scrolls by itself. With names alone it is as `components.md` has it (*The two list panels in a short window*).

**When the list is read again.** An open panel asks for the unread notes again when the count changes and on every `index://changed`, because one note can be fixed as another breaks and the count stays the same. Both are coalesced, as the names list's re-fetch is.

**When the unread count goes absent** (a rebuild, or the index unavailable) an open panel clears the note rows and drops any reply still on its way. It stays open. `Notes are not counted yet.` stands in place of the rows **only if the panel is there for notes: it has shown notes since it was opened, it was opened by the new notes command or by the search line, or it was opened from the strip while there were no names,** so that it would otherwise show its title alone. Otherwise nothing is said about notes, so that someone with refused names alone sees the panel as it is today, during a rebuild too. The same rule and words hold while the index is `Ready` and no count has arrived, after a failed one for instance, and when the list is answered `not ready`. **While the index is `Unavailable`** nothing is being counted, so there the line reads `Notes are not counted while search is off.`

**When a count fails or is late** (architecture.md §3.1.2). After a failed count the last number stays while Serat tries again, so an open panel trusts its own list for its sentence. A count that began before the index left `Ready` never arrives.

**When nothing is left** in an open panel: if it has shown names only, `Every name in this vault can be shown.`, as today; otherwise `Nothing to show here.` It waits for `Esc`. The panel keeps the last title it had.

**When the panel closes** is as today, including when the names count goes absent, and also when the vault changes. The new count joins the vault reset in the store.

`Open` closes the panel and opens the note as the online-only list's `Open` does, with focus in the editor. In a small window it also closes the context flyover, which would cover the note. Two points make it the same as opening a search hit (`components.md`, *Side panes in a small window*), both *to change*: the flyover stays if the open note refuses the switch, and after `Open` from a panel that the search line opened, `Context` shows the results again and one `Esc` closes the search and a flyover that the search had brought up.

**Announcements.** One hidden polite node, **mounted empty with the panel** and filled afterwards: a live region that arrives already filled is often not spoken. It says, for notes: the sentence, the first time there is one since the panel opened; either failure line; `Notes are not counted yet.` or its `Unavailable` form; and `Nothing to show here.` A later load that succeeds is silent, as the names list's is, since the strip button's region announces a changed count. *To change:* the node is part of the notes section and arrives with its text, it repeats the sentence when the number changes, and `Nothing to show here.` is not spoken.

**The panel's description** (`aria-describedby`) is the first section's sentence, or the line standing in its place (a failure, not counted, nothing left). *To change:* after a failed first load, and when nothing is left, it points at nothing.

**Both themes.** `bg-overlay`, `text-primary`, `text-secondary`, hairlines and the `accent-error` dot, as the names panel. No new colour and no rule of its own for dark.

## In the search panel

Notes only; refused names are not counted here. While the unread count is above zero, one line ends the results area, on the same occasions as the online-only line, in `text-secondary`: `Search does not look inside 1 note Serat could not read.` with a text button `Show it`, or `…inside N notes Serat could not read.` with `Show them`. It opens the panel, and focus returns as it does from the online-only line's button. It has no announcement of its own.

## Documents Serat could not read (#432)

Serves: NFR-REL-03, FR-BIN-05, FR-BIN-07, FR-NAV-02, US-22; ADR-0024; NFR-USE-01, NFR-USE-02, NFR-USE-03. **Not built.** A document here is a file of a format Serat has a reader for. It is listed once Serat will not try it again in this session. It leaves the list when it is read or removed.

**Where.** The same strip button, dot and panel as above, so that one place answers what search leaves out. Online-only files keep their own button and list.

| Above zero | Strip button | Panel title |
|---|---|---|
| Documents only | `1 document not read`, `N documents not read` | `Documents Serat could not read` |
| Notes and documents | `2 notes, 140 documents not read` | `Left out` |
| Names and either or both | `3 names, 140 documents left out`, `3 names, 2 notes, 140 documents left out` | `Left out` |

Each count takes its singular. With two kinds or more the button reads `Left out` below `layout.breakpoint-compact`. The counts are never added.

**Sections,** each with a heading when there are two or more: `Notes not read`, then `Not shown` (names), then `Documents not read`. Documents come last because they can run to hundreds and would bury the others.

**Documents are grouped by reason,** so that a sentence true of 300 files is read once. A group is a heading with its count (`Protected (140)`), one sentence in `text-secondary`, and its paths. The groups stand in this order, those the user can act on first.

| Reason | Group heading | Sentence |
|---|---|---|
| `encrypted` | `Protected` | `Serat cannot read protected files. If you can save an unprotected copy in the file's place, Serat will try to read it.` |
| `malformed` | `Damaged` | `Each is damaged, or is not the kind of file its name says. If another app opens one, a fresh copy saved from there may be readable.` |
| `not_readable` | `Could not be opened` | `Serat tries again when the vault is next opened.` |
| `not_stored` | `Text not saved` | `Serat read these but could not put their text in the index. It tries again when the vault is next opened.` |
| `unsupported` | `Not supported` | `Each uses something Serat's reader does not support.` |
| `stopped`, and a reason the page does not know | `Reader stopped` | `Reading took too long or too much memory, or the reader crashed.` |

One section sentence stands above the groups: `Search cannot find the text in these documents. They are in the file tree, and reading them changed nothing.` No line quotes a document or a reader's error.

**A row** is the path (`mono`, `small`, wrapping, never cut). A PDF also has `Open`, a secondary button named `Open <path>`, which does what `Open` on a note row does, with focus in the viewer, and downloads the file first if it has become online only. Other formats have no viewer, so their rows have no button and no click does anything. The path can be selected.

**Hundreds.** Pages of 500, the whole panel scrolling under its heading row, as above. A group cut by the page edge carries on under the next page without a second heading, and its count is of the whole group. There is no filter, sort or bulk action.

**Narrow and short windows, themes.** As the notes section: `Open` sits under its path when the two do not fit on a line, targets are at least 24px, and the tokens are the same in both themes. Headings and sentences are `text-primary` and `text-secondary` on `bg-overlay`; no new colour.

**Keyboard and screen reader.** `Tab` goes from `×` through the sections in order, one stop for each `Open`. Section headings are `h3`, group headings `h4`, and each group is a list, so a screen reader can jump by reason. A panel with no button left to reach is scrolled from its own focus stop. `Esc` and `×` return focus as components.md, *Where focus returns from a strip panel*, says.

**Palette.** `Show documents Serat could not read` (`vault.unread-documents`), no default binding, opens the panel at the documents section. Unavailable with `Open a vault first`, `Documents are not counted while search is off`, `Documents are not counted yet` or `No documents to show`. An absent count is handled as that of notes is, with these words and `Documents are not counted yet.` in the section.

**Spoken.** The button's live region speaks the documents count when it first goes above zero in an opening of a vault, not at each later change: reading a large archive would otherwise talk for minutes. A change in the names or notes count is spoken as before, with the button's full text.

**Not fully searched.** Three things are limits, not failures. They are counted and never listed, and they change neither the strip button, its number nor what is spoken: documents cut short at a limit, documents with no text in them (a scanned PDF), and files over 128 MiB (FR-BIN-05). One line of `text-secondary` says them, in the same words in the panel, at the end of the documents section, and in the search panel:

`Not fully searched: 3 documents that may be incomplete, 12 with no text, 2 files over 128 MiB.`

Only the counts above zero appear, each with its singular, and the first part about documents carries the word (`Not fully searched: 1 document with no text.`). The line has no button. The index state's description also says `2 files are over 128 MiB; their text is not searched.` (FR-BIN-05, *reported in the index status*).

**Extraction off** is said by its own strip fact (`index-state-copy.md`). No file is listed because of it. A failure already known from the cache is still listed.

**In the search panel** the notes line and documents share one line and one button: `Search does not look inside 140 documents Serat could not read.` or `…inside 2 notes and 140 documents Serat could not read.`, with `Show it` or `Show them`. The *Not fully searched* line follows it as visible text, and stands alone when nothing is unread. It appears on the same occasions as the lines around it.

### What the page needs (for the architect)

| Data | Content |
|---|---|
| `IndexStatus.unread_documents` | Documents Serat will not try again this session. Absent means not counted |
| `IndexStatus.too_large_files` | Files of a format with a reader that are over the cap. Absent means not counted. They are not in `unread_documents` or its list |
| `IndexStatus.documents_incomplete` | Documents read but cut short at a limit (`assets.truncated`), without those in the next row. Absent means not counted |
| `IndexStatus.documents_without_text` | Documents read that have no text layer (`assets.needs_ocr`). Absent means not counted |
| `unread_documents_list(offset, limit)` | `total`; `by_reason`, a count for each reason present; `entries` of `path` and `reason`, ordered by reason in the table's order, then by path. At most 500 |
| `reason` | A closed set: `encrypted`, `malformed`, `not_readable` (also a file that changed while it was read), `not_stored`, `unsupported`, `stopped` (time, memory, a crash, and the sandbox and protocol failures). No message text |
| When to ask again | On a change of count and on `index://changed`, as the notes list |

`not_stored` is known only to the running session (the row stays `pending`), so the count and the list must take it from there.

## Query blocks (editor work)

**Needs `app/src/editor`, so it waits for the owner.** A query can miss such a note, which has no type and no fields. The line, under an answer and under an empty one: `1 note could not be read, so these results may miss it.` or `N notes could not be read, so these results may miss them.` It says *may*, because a query by folder or name can still list the note.

## When the note is fixed

A save in Serat or elsewhere indexes it again. The count falls, the row goes, an open panel re-reads its list, and the strip item goes when it has nothing left to count. No message says so. If it fails again it stays listed. A newer Serat that can read it does so when it rebuilds the index. Lifting a lock or a permission may bring no event for the file; the note is then read at the next rescan or the next opening of the vault. Serat also tries by itself once, 30 s after it has built the index or compared the whole vault, so a short lock then clears without the user. A note the user opens is read again too, and leaves the list shortly after its text is on the screen.

## Keyboard and screen reader

As *Names not shown*: `Tab` reaches the strip button, `Enter` or `Space` opens the panel and moves focus to it, `Esc` closes and returns focus. `Tab` goes from `×` through each `Open` in order, then to the names list if there is one. The quick switcher is unchanged: it finds such a note by name and path, not by its headings or aliases.

`Show names not shown` is unchanged. Notes get a command of their own, `Show notes Serat could not read` (`vault.unread-notes`), no default binding, which opens the same panel.

| The unread count | The new command is unavailable with |
|---|---|
| No vault open | `Open a vault first` |
| Absent, the index `Unavailable` | `Notes are not counted while search is off` |
| Absent otherwise | `Notes are not counted yet` |
| Zero | `No notes to show` |

## From the backend

As ruled in architecture.md §3.1.2 and `contracts/ipc.rs`, `notes.unread_reason` in `INDEX_VERSION` 20, `IndexStatus.unread_notes` and `unread_notes_list` are built.

## Where the work is

| Part | Where |
|---|---|
| The reason on the row, the count, the command | `crates`, `contracts`, `schema` |
| The strip item and panel, the palette command, both search lines | `app/src`, outside `app/src/editor` |
| The query line | `app/src/editor` |
