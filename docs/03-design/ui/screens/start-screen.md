# Screen: Start, no vault open

Serves: FR-VLT-01, NFR-USE-02, US-01 (tasks #151, #464). Design basis: architecture.md §3.4, *Which vault opens at launch* and gap a. With no vault the editor column shows `No vault open` and `Open vault…`, and nothing else.

## The last vault was not opened (#464)

**Not built.** At launch Serat leaves the remembered folder alone when it is empty or cannot be found, which usually means that its drive is not connected. Saying only `No vault open` would invite the person to pick that same empty folder, which opens it. So in this one case the screen says what happened, in the `ui` family, as one column of at most 36em in the middle of the editor column, text aligned left:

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
- **Keyboard.** Focus starts on `Try again`, then `Tab` goes to `Open vault…`. `Enter` or `Space` presses. No new command or chord; `Open vault…` stays in the palette. `Try again` is described (`aria-describedby`) by items 1 to 3, so that a screen reader says why it is there.
- **Narrow.** The column takes the width there is, with `space.5` padding; the buttons wrap onto two lines.
- **After any vault has been open in this window,** the screen is the plain one again, also after a reload: the page notes in `sessionStorage` that it has had a vault and then ignores `vault_left`. If the storage cannot be used, it goes by this load alone.

**What serat-app has to say.** One field, `BootInfo.vault_left: Option<String>`: the remembered path that launch did not open for this reason, absent otherwise. It does not say whether the folder is empty or gone, since the words and the advice are the same. A folder that answers with an error is not left: it is opened, and its index state explains it. The page cannot send a path (ADR-0012), so `Try again` needs one command with no arguments, `open_last_vault() -> Option<VaultOpened>`: launch's own check and then the open, `None` if the folder is still empty or cannot be found, and also once any vault has been opened, since it never switches.

## The vault at launch is still being opened (#468)

Serves: NFR-PRF-01, NFR-USE-02, FR-VLT-01, US-01; ADR-0014. **Not built.** When the folder that launch is to open, the remembered one or the one given with `--vault`, does not answer at once, the window appears without it. Nobody knows whether it will answer. The page is given the path and cannot tell the two apart, so the words on the way to a vault fit both.

**No flash.** For the first second after the window appears the editor column is empty: not `No vault open`, not this screen. Most vaults that are only slow arrive within it. `Open vault…` is in the palette meanwhile. After a second, if there is still no answer, the screen of #464 stands, with these words:

| Order | Words |
|---|---|
| 1 | `Opening your vault…` |
| 2 | its full path |
| 3 | `The folder has not answered yet. If it is on a drive or a network share, check that it is connected.` |
| 4 | `Opening…` (in the place of `Try again`, `aria-disabled`), `Open vault…` |
| 5 | `You can open another vault in the meantime. This one then stays closed.` |

- There is no spinner, no progress bar, no timeout and no giving up. The window closes as usual.
- The screen takes no focus. It is announced once, by its heading and path (`role="status"`, present and empty before).
- **`Open vault…`** works as on the other screens. Cancelling the dialog, or a pick that fails to open, leaves this screen as it was. **A folder the person picked is the vault that ends up open**, whichever answers first; the late one is dropped without a word.

**When it answers.** The mechanism is architecture.md §3.4, *When the launch folder does not answer at once*. *Untouched* means that since the window appeared the person has typed nothing, pressed nothing and run no command.

| `launch_result` | What happens |
|---|---|
| `opened`, and the person is untouched | As an ordinary launch: the tree, then the last note, with focus where a launch puts it |
| `opened` otherwise | The tree and the note appear, and focus is not moved: an open palette, panel or dialog stays as it is. Focus that was on a button of this screen goes to the file tree, never into the note, so that a second `Enter` writes nothing. A note already in the editor stays |
| `left` | The screen of *The last vault was not opened*, with its words: only the remembered folder can be left |
| `failed` | The failed screen, below |
| `overtaken`, `opened` for a vault that is not the page's, or the command fails | Nothing of the launch is shown. The page shows the vault that is open. If there is none, because the other open failed or has not finished, the plain screen stands, `No vault open` with `Open vault…`, until an `index://status` with an id leads the page to the vault. That replaces the screen as for `opened` above, without moving focus except off the button |

**The failed screen** takes the items of the opening screen:

| Order | Words |
|---|---|
| 1 | `Your vault was not opened` |
| 2 | the full path |
| 3 | `Serat could not open this folder.` |
| 4 | `Open vault…` |
| 5 | `System message: <message>`, in `text-secondary`, as for a failed save; absent when there is none |

There is no `Try again`: its command opens the remembered vault, which a `--vault` is not, and does nothing once a vault has been announced. A vault that the page had already adopted is reset first, as after a failed pick.

**Nothing moves under the pointer.** The three screens have the same items in the same places. `Opening…` turns into `Try again` on `left`. On `failed` it goes and **its place stays empty** (not drawn, not focusable, `aria-hidden`), so that `Open vault…` does not move; the message comes below the buttons for the same reason. Item 3 keeps the height of the longer text at the width there is. The change is announced once by the new heading and takes no focus, also when nothing had it; focus that was on `Opening…` goes to the button in its place, and on `failed` to `Open vault…`.

**An answer within the first second** finds no opening screen. The `left` or failed screen then stands at once, as at an ordinary launch: focus starts on `Try again`, or on `Open vault…` where there is none, and no place is kept empty.

**What the page is given** is `BootInfo::opening`, the path, and `launch_result()`. Every load that has `opening` asks, after a reload too, and is answered as things then stand. The note in `sessionStorage` that a vault has been open does not count for `opening`, only for `vault_left`: an `opening` that is out of date is answered with `overtaken`.
