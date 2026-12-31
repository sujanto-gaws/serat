# Screen: Online-only files, the mark, the download and the embed placeholder

Serves: FR-VLT-12, NFR-USE-01, NFR-USE-02, NFR-PRF-02 · US-43
Design basis: ADR-0018 §P2 rule, brief C and Amendment 1; constraints C-01, C-02; components.md §1, §2, §5 and §6. Copy: `index-state-copy.md`, section *Online-only files*. Built so far: task #296. The embed, transclusion and preview placeholder is task #303.

## The idea

An online-only file is an ordinary file that is somewhere else. It keeps its place in the tree, its name and its links. Serat adds one quiet mark, and fetches the file only when the user asks for that file. Nothing here is a warning: no brass, no rust, no banner.

## The mark

A cloud outline, the shape the sync clients already use for this, so it needs no legend. It is ratified as built, with a fixed size and a tooltip.

| Property | Value |
|---|---|
| Drawing | Outline only, no fill, stroke 1.3 on a 16-unit box, `currentColor` |
| Colour | `--serat-text-secondary`, also on hovered and selected rows |
| Size | 16px square everywhere (the `tokens.json` iconography size): tree and switcher rows, pane, status strip and embed placeholders |
| Tree row | Last item, pushed to the right end (`margin-inline-start: auto`, 8px minimum gap). The name truncates first; the mark never shrinks. A paired asset row follows the asset. Folders are never marked |
| Switcher row | Directly after the title, before alias and folder |
| Accessible name | The SVG is `aria-hidden`. The row or option name ends `, online only` |
| Tooltip | A wrapper with `title="Stored online only"` |

It is drawn only for `local === false`. `true`, `null` and an absent field draw nothing.

## The pane

It takes the editor's place for the one file the user is opening. The editor and its buffer stay mounted behind it.

```
                  (cloud) annual-report.pdf

                       Downloading…
               [=====     indeterminate     ]
                  3.0 MiB of 12.0 MiB

                        [ Cancel ]
        Cancel stops Serat waiting. Your sync app may
                 still finish the download.
```

Centred column, `space.8` (32px) padding, at most 360px of text. The 360px and the bar's 320px are this pane's own dimensions; no token holds them. File name in `ui` 600, everything else `--serat-text-secondary`. The bar is a native `<progress>`, `min(320px, 100%)` wide, `accent-color: --serat-accent-interactive`. Buttons are secondary (components.md §6), at least 24px high.

### States

| State | Text | Control |
|---|---|---|
| Waiting for the user (restored, cancelled, freed under a viewer) | `Stored online only` | `Download` |
| Downloading | `Downloading…`, bar, amount line, the Cancel note | `Cancel` |
| Download failed (`io`) | `Couldn't download this file. Check your connection, then try again.` | `Retry` |
| File gone (`not_found`) | `This file is no longer on disk.` | none |
| Any other error | `This file couldn't be opened.` | `Retry` |

### The progress line

The progress line is in the pane, not in the strip. Progress belongs to the file, and a pane's download never outlives its pane, because replacing the pane cancels it. An embed's download shows its progress in its placeholder (below).

| Bytes read | Size known | Bar | Amount line |
|---|---|---|---|
| 0 | no | indeterminate | none |
| 0 | yes | indeterminate | `12.0 MiB to download` |
| above 0 | yes | determinate | `3.0 MiB of 12.0 MiB` |
| above 0 | no | indeterminate | `3.0 MiB downloaded` |

The bar stays indeterminate at zero bytes even when the size is known: a sync client may fetch the whole file before the first read returns, and a bar resting at 0% reads as stuck. No percentage, time estimate or speed is shown. The provider is not named ("OneDrive", "iCloud"), because nothing tells Serat which it is.

**Contract request (architect).** `vault://hydrating` should carry the file's size, as an optional `total_bytes` taken from the stat `hydrate` already holds. Today only the list and the viewer know the size, so an open from the tree, the switcher or a link cannot say how big the wait is, which is what the user needs to decide whether to cancel. **Closed by task #305:** every event of a download carries `total_bytes`, absent when the metadata says 0, and the amount line then follows the table above.

## The list

The strip button `N files online only` sits after *names not shown* and toggles the list, as built: the refused-names dialog chrome, rows of path (mono), size and `Open` (size and button level with the path's first line, however far the path wraps), pages of 500, and no action over more than one file. Hidden at zero or when the count is absent.

The search panel also opens this list, and focus then returns there (`screens/unread-notes.md`, *Search and online-only files*, #403).

## Embeds, transclusions and previews (#303)

None of these downloads by being drawn. Each shows a placeholder where the content would be.

```
  ┌ 1px dashed border-hairline, radius.sm ───────────────┐
  │ (cloud) holiday.png   Stored online only  [Download] │
  └──────────────────────────────────────────────────────┘
```

The dashed outline is the tree's existing sign for "not here yet". `ui` family, `typography.small`, no fill. It wraps at narrow widths and never exceeds the prose measure. The file name is set with `textContent`, never as HTML.

| State | Content after the name |
|---|---|
| Online only | `Stored online only`, `Download` |
| Downloading | `Downloading…`, the amount line, `Cancel` (no bar: the box stays one line high where width allows) |
| Failed | `Couldn't download.`, `Retry` |
| Gone or other error | The existing not-loaded placeholder |
| Done | The placeholder is replaced by the content; focus and scroll position do not move |

| Surface | How it learns the file is online only |
|---|---|
| Image embed (`![[…]]` or `![alt](address)`), live preview and split preview | One `asset_info` without `hydrate`; `local === false` gives this placeholder. The split preview asks before it draws, so an online-only picture gets no `<img>` (#452). Live preview draws first and asks after the `<img>` fails, and also asks about a picture whose source shows because the caret is on its line, once per path, after the pause, so that *Download online-only file* finds it (#459) |
| `![[note]]`, `![[note#…]]` transclusion | Transclusion is not built, so until it is: a locality probe, `asset_info` without `hydrate`, and `local === false`. When it renders content, its `read_file` answering `NotLocal` replaces the probe |
| Hover and link previews | The same answer. These are not built; when they are, closing the card cancels its download |
| PDF embed chip | The chip carries the mark, from `AssetInfo::local` of the asset's path (`asset_info` without `hydrate`, which opens nothing). Activating it opens the viewer, which is an explicit open and downloads |
| Embed of a binary with no viewer (neither PDF nor image) | The same probe. It shows this placeholder with `Download`, which downloads in place and opens no viewer (ADR-0018 §P2 rule item 5, *Click Download*). Activating the placeholder outside the button does nothing. Once local, it is the ordinary chip |

- `Download` makes one `hydrate` call for one path. There is no "download all", also when a note embeds many online-only files.
- Download state is kept by path, outside the widget. CodeMirror destroys widgets on scroll and reveal, and that must not cancel. A download is cancelled only when the last surface waiting for that path goes: closing or replacing a host note does not cancel while another placeholder or the pane awaits the same file. If the user opens that file, the pane takes over the call in flight.
- A click on the button does not move the caret or reveal the source. A click elsewhere on the placeholder behaves as on any widget.
- When the download ends the widget must request the image again, so its identity includes a counter that the download advances.

## Keyboard

No new default chord.

| Where | Keys |
|---|---|
| Opening a file from the tree, switcher, link, search or backlinks | As for any file. If the pane appears where focus would have gone to the editor, the pane takes it |
| `⌘2` (`Ctrl+2`) | Command `Focus editor pane` (`editor.focus`, `Mod-2`). It focuses the pane while the pane stands in for the editor, otherwise the editor. Nothing registers it yet |
| Pane | `Tab` reaches `Download`, `Cancel` or `Retry`. `↵` and `Space` activate. `Esc`, with focus inside the pane, is `Cancel` while downloading |
| After `Cancel` | Focus moves to `Download` |
| Download ends | Serat moves no focus (ADR-0018 Amendment 1), also when focus was inside the pane. `⌘2` (`Ctrl+2`) reaches the editor |
| Embed placeholder | Its button is in the Tab order |
| Palette | `Focus editor pane` (`editor.focus`), `Show files online only` (`vault.online-only`), `Download online-only file` (`file.download`: the pane's file, or the embed the cursor is in), `Cancel download` (`file.download-cancel`: the same target). Unavailable rows stay listed with their reason |
| List | `Esc` closes and returns focus to where it was (`components.md`, *Where focus returns from a strip panel*); `Tab` reaches the rows and each `Open` |

The two palette commands make the actions reachable while the cursor's line shows embed source instead of the placeholder.

## Responsive

| Width | Behaviour |
|---|---|
| Below `layout.breakpoint-narrow` | No change to the pane |
| Below `layout.breakpoint-compact` | Pane padding `space.5` (16px), long names break anywhere. The list spans the window above the strip. The mark stays in the tree flyover |

## Accessibility

- The pane is a `section` labelled by the file name. Its state sentence is `role="status"`, so each change is announced once. The amount line and the bar are not live.
- The bar is labelled `Download progress`.
- In an embed, the button's accessible name includes the file: `Download holiday.png`, `Cancel download of holiday.png`.
- State is never carried by the mark or colour alone: the words are always present in text or the accessible name.
- Reduced motion: the native indeterminate bar is the only movement, and the text already says the same.

## Linux

`local` is unknown there (ADR-0018 §P2 rule item 1), so no mark, count, list, pane or placeholder appears, and files open as they always have. The palette commands stay listed as unavailable. Their reasons, and the empty list, say there is nothing to show; they never say that every file is stored on this computer.

## Changes to the #296 build

1. `CloudGlyph`: fixed 16px everywhere, not `1em`; wrapper with `title="Stored online only"`.
2. Tree row: the mark is the last item, at the right end.
3. Pane: at zero bytes with a known size, show `12.0 MiB to download` and keep the bar indeterminate, also on the first event.
4. Pane: `Esc` cancels; focus goes to `Download` after cancel; completion moves no focus. Register `Focus editor pane` (`editor.focus`, `Mod-2`, `Ctrl+2` on Windows and Linux) in the `CommandRegistry`, focusing the pane when it stands in for the editor.
5. Pane: labelled by the file name; buttons at least 24px high; `space.5` padding below 720px.
6. Palette: add `file.download` and `file.download-cancel`.
7. Copy: the two "nothing to show" strings in `index-state-copy.md`.
8. Merge: this branch's components.md paragraph and `index-state-copy.md` section replace the provisional ones.
