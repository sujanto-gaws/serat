# Screen: Start, no vault open

Serves: FR-VLT-01, NFR-USE-02, US-01 (tasks #151, #464). Design basis: architecture.md §3.4, *Which vault opens at launch* and gap a. With no vault the editor column shows `No vault open` and `Open vault…`, and nothing else.

## The last vault was not opened (#464)

At launch Serat leaves the remembered folder alone when it is empty or cannot be found, which usually means that its drive is not connected. Saying only `No vault open` would invite the person to pick that same empty folder, which opens it. So in this one case the screen says what happened, in the `ui` family, as one column of at most 36em in the middle of the editor column, text aligned left:

| Order | What | Words |
|---|---|---|
| 1 | Heading | `Your last vault was not opened` |
| 2 | The folder, in `mono` | its full path |
| 3 | Text | `The folder is empty or cannot be found. If it is on a drive or a network share, connect it, then try again.` |
| 4 | Buttons, side by side | `Try again` (primary), `Open vault…` (secondary) |
| 5 | Text, `typography.small`, `text-secondary` | `If you moved your vault, choose it with Open vault…. Do not choose this folder while it is empty unless you want a new vault there: notes written into it are hidden when the drive is back.` |

- **`Try again`** looks at the same folder as launch did. If it now has something in it, the vault opens as from `Open vault…`. If not, and the page still has no vault, the screen stays and a line under the buttons says `The folder is still empty or cannot be found.`, announced at each press (`role="status"`, present and empty before). While it runs the button reads `Checking…`, is `aria-disabled` and keeps focus. A vault that then fails to open is reported as any failed open is.
- **Nothing tries by itself,** and there is no second confirmation for a folder picked in the dialog: a folder the person picks is opened whatever it holds.
- **The path is not cut.** It wraps anywhere and can be selected, because the person has to recognise the drive and the folder. It follows the file-name rule of `search-panel.md`, inside `<bdi>`.
- **Keyboard.** Focus starts on `Try again`, then `Tab` goes to `Open vault…`. `Enter` or `Space` presses. No new command or chord; `Open vault…` stays in the palette. When a vault takes the screen's place, focus that was on it, or nowhere, goes to the file tree. `Try again` is described (`aria-describedby`) by items 1 to 3, so that a screen reader says why it is there.
- **Narrow.** The column takes the width there is, with `space.5` padding; the buttons wrap onto two lines.
- **After any vault has been open in this window,** the screen is the plain one again, also after a reload: the page notes in `sessionStorage` that it has had a vault and then ignores `vault_left`. If the storage cannot be used, it goes by this load alone. With that note, or with `vault_left`, this load may follow a reload over a vault that is open, so the editor column stays empty until `index_status` has answered or failed.
- **If that takes more than a second,** the plain screen stands with `Checking which vault is open…` in the place of `No vault open`, and `Open vault…` under it, which works: if a vault turns out to be open, picking is an ordinary switch. There is no path, since the page has none. The words are announced once (`role="status"`) and the screen takes no focus. When the answer comes, a vault that is open replaces the screen without moving focus from a panel or the palette, and focus that was on the button goes to the file tree. Otherwise the screen of the answer stands, plain or *The last vault was not opened*, and takes no focus either.

**What serat-app has to say.** One field, `BootInfo.vault_left: Option<String>`: the remembered path that launch did not open for this reason, absent otherwise. It does not say whether the folder is empty or gone, since the words and the advice are the same. A folder that answers with an error is not left: it is opened, and its index state explains it. The page cannot send a path (ADR-0012), so `Try again` needs one command with no arguments, `open_last_vault() -> Option<VaultOpened>`: launch's own check and then the open, `None` if the folder is still empty or cannot be found, and also once any vault has been opened, since it never switches.
