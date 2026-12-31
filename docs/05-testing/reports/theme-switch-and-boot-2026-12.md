# Theme switch cost and the first frame (theming study task 8, #369)

Serves NFR-USE-03, NFR-PRF-02, NFR-PRF-01. Feeds #265. **Nothing here decides a budget:** headless Chromium in the development container, not WebView2, WebKitGTK or the reference machine. Load was 4.7 to 7.0 on 4 cores, with another check running.

## Theme switch on the 5,000-line note

`npx playwright test --project=theme` in `bench/editor-latency` (TC-197, about 30 s), on `dd0328d`, three runs. Ranges are of the three runs' figures.

| Click | Click to frame, median | Longest main-thread task, median (max) |
|---|---|---|
| System to Light, no colour change (control) | 24.1 to 29.0 ms | 2.2 to 5.0 ms (10.1) |
| Light to Dark | 25.3 to 28.9 ms | 4.5 to 6.5 ms (10.4) |
| Dark to light | 26.9 to 28.7 ms | 4.1 to 7.8 ms (12.1) |

"Click to frame" runs to the second animation frame after the click, so its floor is one to two 16.7 ms frames, about 25 ms on average: the control shows it. A switch costs a few milliseconds, normally within one frame.

## Ground of the first painted frame

Painted frames from a CDP screencast, the stored theme answered by a stub with no IPC delay.

| OS | Forced | `prefers-color-scheme` reports | What reached the screen, three runs |
|---|---|---|---|
| dark | Light | light (the native theme reaches the page) | light only, 3 of 3 |
| light | Dark | dark (reaches) | dark only, 3 of 3 |
| dark | Light | dark (does not reach) | dark first, then light 117 and 233 ms later, 2 of 3; light only, 1 of 3 (see below) |
| light | Dark | light (does not reach) | light first, then dark 83, 150 and 133 ms later, 3 of 3 |

A screencast can skip frames, so "light only, 1 of 3" may be a dark frame that was missed. The reviewer's own runs saw the flash in 6 of 6.

So the flash depends on one thing: whether the window theme reaches the media query before the first paint. Where it does not, expect a frame of the other ground until `get_ui_settings` answers. A real IPC round trip can only lengthen it. Not covered: the native window and webview background before the page paints.

## Startup and typing

From the existing harness on hosted runners (`budgets.yml`), three runs on `main` before the dark theme and the switch (#486 `7a53c3b`, #487 `7cf7d77`, #488 `9166b56`) and three after (#578 `1b84779`, #580 `9670271`, #582 `9f69173`).

- **Typing (NFR-PRF-02):** unaffected as far as this harness sees, **for the default theme only**: the typing runs never force dark. All 18 subject verdicts before and all 18 after are PASS, with 99.4 to 100 % of keys on time.
- **Startup (NFR-PRF-01):** **not decided.** The hosted Windows Serat term at p95 was 168, 556 and 342 ms before, and 522, 410 and 359 ms after. The spread within either group is far larger than any difference between them. Only the reference machine can answer, and no figure from it is claimed here.

## Linux probe, for the owner

Needs a real Linux desktop. About ten minutes. It answers: does Serat's theme reach `prefers-color-scheme` in WebKitGTK?

1. Set the desktop to **light**. In the Serat folder run `cargo run -p serat-app` (a debug build, so the inspector works).
2. Click `Theme:` in the status strip until it reads `Theme: Dark`.
3. Open a note and right-click in its text, then **Inspect Element** (or press Ctrl-Shift-I). In the Console run `matchMedia('(prefers-color-scheme: dark)').matches`. Note `true` or `false`.
4. Close Serat and start it again. Watch the window as it opens: note any light flash. Run the line of step 3 again.
5. Click until `Theme: System`. With Serat open, switch the desktop to dark. Note whether the label changes to `(dark)`.
6. Set the desktop to dark and repeat steps 1 to 4 with `Theme: Light`, watching for a dark flash.

Send back: each `true` or `false`, flash or no flash, the label in step 5, the desktop environment, and the output of `pkg-config --modversion webkit2gtk-4.1`.

Reading it, for steps 3 and 4:

- `true` with Dark and `false` with Light, and no flash: the theme reaches the page in time.
- The same answers **with** a visible flash: the theme arrives, but too late for the first paint. #265 depends on this case.
- Anything else: the theme does not reach the page.

In the last two cases the initialisation script of theming study §2.3 is the remedy to weigh.
