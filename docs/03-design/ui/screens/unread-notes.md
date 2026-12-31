# Notes Serat could not read (#402)

Serves: US-05 ("never wonder whether something was missed"), FR-NAV-01, FR-NAV-02, FR-VLT-01, NFR-USE-01, NFR-USE-02, NFR-USE-03. ADR-0002 (the index is rebuilt, not migrated). Not built; nothing here is built before the owner's answer (plan §8, D1).

Such a note is rare. The index keeps it by name only: it is in the tree and the switcher, and search, backlinks and queries do not know what is in it (task #58; task #400 adds a parser that fails outright). Nothing says so today.

| Reason | When | Words on the row | `Open` |
|---|---|---|---|
| `parser_failed` | Serat's parser failed on the text | `Serat failed to read it. This is a fault in Serat, not in your note.` | Yes. It opens and saves as usual |
| `not_utf8` | The bytes are not UTF-8 | `It is not UTF-8 text, so Serat cannot open it either. Save it as UTF-8 in another app.` | No |
| Any other | A reason added later | `Serat could not read it.` | Yes |

A note with bad frontmatter is not listed: its body is indexed. Online-only files have their own list (`online-only-files.md`).

## One strip item, shared with names not shown

No new item. This joins *Names not shown* (`file-tree.md`): the same button, dot, place, panel and focus rules. Both say that Serat had to leave something of the vault out, and both are rare. The online-only count is not joined: it is an ordinary state, can be large, and would hide one faulty note among hundreds.

**Narrow windows.** The strip gains nothing to fit, so it needs no new step. The item never shrinks, as today.

| What is left out | Button text | Panel title |
|---|---|---|
| Names only | `N names not shown`, as today | `Names not shown`, as today |
| Unread notes only | `1 note not searched`, `N notes not searched` | `Notes not searched` |
| Both | `N files left out`, the sum of the two counts | `Files left out` |
| Neither | No button | An open panel reads `No files are left out.` |

At the names cap the sum reads `1000+ files left out`, spoken `1000 or more files left out`. The counts are absent unless the index is `Ready`; an unread count that is absent counts as none. The live region says the button text, coalesced as today.

## The panel

With both kinds there are two sections, each with a heading (`ui-medium`), unread notes first because something can be done about them. With one kind there is no section heading.

| Part, unread notes | Words |
|---|---|
| Section heading | `Not searched` |
| Sentence | `Serat could not read what is in this note. Search, backlinks and queries may miss it. It is in the file tree, and Serat has not changed it.` For more than one: `…what is in N notes. Search, backlinks and queries may miss them. They are in the file tree, and Serat has not changed them.` |
| Row | The path (`mono`, `small`, wrapping, never cut), the reason (`ui`, `small`, `text-secondary`), and a secondary button `Open`, at least 24px high, named `Open <path>` |
| Footer | `A note leaves this list once Serat can read it.` |

The names section is as `file-tree.md` has it, its heading `Not shown`. Paths follow its untrusted-text rule. Rows are in path order, paged as the online-only list is. Loading, failure and retry are as there, each section on its own.

`Open` closes the panel and opens the note as the online-only list's `Open` does, with focus in the editor.

**Both themes.** `bg-overlay`, `text-primary`, `text-secondary`, hairlines and the `accent-error` dot, as the names panel. No new colour and no rule of its own for dark.

## In the search panel

While the total is above zero, one line ends the results area, under the hits or under the no-matches message, in `text-secondary`: `1 file is left out of search.` with a text button `Show it`, or `N files are left out of search.` with `Show them`. It opens the panel; `Esc` returns focus to the button. It is part of the results' text and has no announcement of its own. It is not shown before a search has run, or while the panel says the index is off or being built.

## Query blocks (editor work)

**Needs `app/src/editor`, so it waits for the owner.** A query can miss such a note, which has no type and no fields. The line, under an answer and under an empty one: `1 note could not be read, so these results may miss it.` or `N notes could not be read, so these results may miss them.` It says *may*, because a query by folder or name can still list the note.

## When the note is fixed

A save in Serat or elsewhere indexes it again. The count falls, the row goes, an open panel re-reads its list, and the strip item goes with the last one. No message says so. If it fails again it stays listed. A newer Serat that can read it does so when it rebuilds the index.

## Keyboard and screen reader

As *Names not shown*: `Tab` reaches the strip button, `Enter` or `Space` opens the panel and moves focus to it, `Esc` closes and returns focus. `Tab` goes from `×` through each `Open` in order, then to the names list if there is one. The palette command keeps its id, `vault.refused-names`, and is named `Show files left out`; unavailable: `No files are left out`, or `Open a vault first`. No default binding. The quick switcher is unchanged: it finds such a note by name and path, not by its headings or aliases.

## Asked of the backend (for the architect to rule)

- **The index records why.** Today an unread note is a `notes` row with no `blocks` row, which an empty note can be too. A nullable reason on the row, set and cleared by every index write. A schema change, so the version rises and the index is rebuilt once (ADR-0002).
- **`IndexStatus.unread_notes`:** an optional count, absent unless `Ready`, sent again when it changes.
- **A paged list command,** `unread_notes_list`, in the shape of `not_local_list`: the total, and for each entry a vault path and a reason from a closed set.

## Where the work is

| Part | Where |
|---|---|
| The reason on the row, the count, the command | `crates`, `contracts`, `schema` |
| The strip item and panel, the palette name, the search line | `app/src`, outside `app/src/editor` |
| The query line | `app/src/editor` |
