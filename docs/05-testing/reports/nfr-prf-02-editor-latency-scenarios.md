---
project: Serat
artifact: NFR-PRF-02 editor latency, the other scenarios and the real-IPC arm (task #61)
phase: 05-testing
owner: test-engineer
serves: NFR-PRF-02, FR-EDT-01, US-35, C-06
cites: architecture.md 9.3, ADR-0016, task #11, #42, #60
---

# NFR-PRF-02: the remaining scenarios, the fixture variants and the real-IPC arm

**Status:** harness landed; **figures are INFORMATIONAL, not evidence for the budget.** **Run by:** test-engineer, 2026-11-12, on `te61` (branch `task/p1-61-prf02-scenarios`).

## Read this first: the controls failed in this session

Rule E0's own precondition is that the positive control passes in the same run. **It did not.** The bare-`contenteditable` positive control read **98.3% on time (strict, n=300), below its 99% bar** (INDETERMINATE at -4/0/+4 ms = 97.7/98.3/98.3%). The cause is the machine: this container has 4 CPUs and was shared with other agents' builds and test runs, with a load average of 14-30 for the whole session (13:34: 18.9/23.9/29.6; 13:55: 9.8/12.1/17.2). Every result line prints its load average. Under that load a trivial editor already drops frames, so **no figure below says the editor is over or under budget.** They show that the scenarios run, that the carets land where they claim, and where the editor is *relatively* worse. A re-run on a quiet machine is owed before any of this is compared with a gate (and the reference-machine run, not headless Chromium, is the gate: architecture 9.3).

The negative worst-absent-key margins on some lines (-15.9 ms, -29.1 ms) are a further symptom: an absent Event Timing entry is only provably on time when the main thread ran `requestAnimationFrame` on time, and under this load it did not (the stale-anchor counts are on the same lines).

## Basis (every figure, §9.3)

| | |
|---|---|
| Engine | headless Chromium **153.0.8010.12**, `executablePath /opt/pw-browsers/chromium` (full binary, new headless), not gate-eligible |
| Refresh interval | R = 16.70 ms on every run (valid, >= 16) |
| Harness | Playwright 1.63, rule E0 (`measure.ts`), workers 1, 500 keystrokes per cadence, strict (100 ms) and phase-swept (seeded) |
| Note | the 5,000-line fixture (`buildFixtureNote`), LF unless the line says CRLF or BOM+CRLF |
| Build | `app/dist-bench` from this branch (`npm run build:bench`) |
| Machine | 4 CPUs, shared, load average 10-30 (see above) |
| Mode | report only: no scenario gates; `--no-deps` was used because the controls failed |

## Scenarios (task #61)

On-time share at threshold 0; the verdict is E0's (PASS / INDETERMINATE / FAIL, from the -4/0/+4 ms shares). p95 frames is 1 unless stated.

| Scenario | Strict | Swept | What is measured |
|---|---|---|---|
| table cell | 93.6% INDETERMINATE (p95 frames 2) | 95.2% INDETERMINATE | typing in the first cell of the last row of a revealed pipe table near the middle; a solo run earlier in the session read 80.0% FAIL / 90.0% INDETERMINATE |
| link-dense paragraph | 97.0% INDETERMINATE | 98.0% INDETERMINATE | typing after the first of three wikilinks of a paragraph |
| Enter mid-note | 96.2% INDETERMINATE | 98.8% INDETERMINATE | 500 Enters at the end of a paragraph (the note grows by a line a key); keydown only, no native input event |
| Backspace across a bold delimiter | **99.4% PASS** | **99.2% PASS** | from after the closing `**` of a 526-character bold span: the first two keys delete the delimiter, the rest delete inside what is then plain text |
| split preview | 93.2% INDETERMINATE (p95 frames 2; max entry 280 ms) | 96.4% INDETERMINATE | live preview off; source pane plus the rendered preview, typing at a paragraph end |
| CRLF fixture | 98.2% INDETERMINATE | 96.8% INDETERMINATE | the same 5,000 lines loaded as CRLF, typing mid-note |
| BOM + CRLF fixture | 98.6% INDETERMINATE | 98.4% PASS | the same, with a U+FEFF in front |

What stands out even through the load: the table cell and the split preview are the two scenarios that read below the others on both cadences and are the only ones whose strict p95 is 2 frames; the table cell's solo run (less contention for that one) was the lowest figure of the session. The CRLF and BOM variants are within the noise of the LF mid-note figure, which is what the design predicts (CodeMirror holds the same lines; only the load path differs).

## The real-IPC arm

Mid-note typing in bursts (25 keys, then 950 ms more, so the 1 s autosave fires about 50 ms before the next burst's first key), in two arms on one run. In the **real** arm every IPC command goes to a real `serat-app` `AppState` with a real vault open, behind a loopback bridge (`crates/serat-app/examples/editor_ipc_bridge.rs`). After each run the harness asserts the note on disk is the fixture plus exactly the 500 typed characters, so the saves provably went through `save_patch` and the byte-range patcher.

| Arm | Strict | Swept |
|---|---|---|
| stub (instant IPC) | 98.2% INDETERMINATE | 97.8% INDETERMINATE |
| **real serat-app** | **98.8% PASS** | 95.4% INDETERMINATE |

Bridge-side time per command (cumulative over the two cadences of the real arm): `save_patch` n=40, **p50 455 ms, p95 723 ms, max 976 ms** (write, hash, patch, rename and submit to the index); `note_opened` p50 0.5 ms; `read_file` p50 0.6 ms; link resolution and the settings and status calls under 0.1 ms. The save is slow on this machine and it is off the renderer's main thread, so it did not cost the keystrokes frames beyond the stub arm's figure: the real arm is not worse than the stub arm beyond noise. The `save_patch` figure is the one to re-take on a quiet machine, because under a load of 10-30 on 4 CPUs the `fsync` and the index writer are starved.

**What the real arm does not include.** Tauri's own transport between the webview and the Rust process (WebView2's message channel, the custom-protocol serialisation). The bridge is a separate process on loopback. That cost is per call and small next to the 455 ms above, but it is not measured. It also cannot show what WebView2 does that headless Chromium does not.

## Comparability note

The stub's `save_patch` now returns a fake success (a plausible `FileWritten`) instead of `null`. Subject-arm figures taken before task #61 (#11, #60, #95) and after it are therefore not strictly comparable: a debounced save that fires during typing now takes the editor's success path. The bridge is additionally token-protected and temp-directory-only (review of #61), so a stray page cannot write through it.

## What would change these figures

1. A quiet machine: the positive control at or above 99% in the same run, then the whole table re-taken (README: "do not read a red subject test as over budget unless the controls passed").
2. The reference machine and WebView2.
3. Engine moves re-baseline the controls before any figure counts (§9.3); this is Chromium 153.0.8010.12.

## Findings

| # | Finding | Owner |
|---|---|---|
| 1 | Table cell and split preview are the weakest scenarios on both cadences (strict p95 frames 2). Worth a profile once the machine is quiet; no claim is made yet. | vue-frontend-dev, after a quiet re-run |
| 2 | `save_patch` is 455 ms p50 / 976 ms max for a 5,000-line note on this machine, through the real patcher and index submit. It is off the keystroke path (the debounced save runs in the bridge process). Re-measure quiet. | rust-core-dev, after a quiet re-run |
| 3 | The harness cannot reset a buffer by re-opening the same note path through `__seratBenchOpenNote`; scenarios that mutate the text reload the page. Recorded in the README. | none |
| 4 | Enter and Backspace raise no native `input` event (CodeMirror handles them in `keydown`), so those two scenarios do not check input counts; the keydown-entry invariant still applies. Recorded in the README. | none |

## Verdict

Harness: GO (all scenarios run, carets asserted, the real saves verified on disk, mutation of the scoring unchanged from #11). **Budget evidence: none from this session.** Figures: informational until a quiet re-run passes the controls.

## The fenced `sq` block widget's draw cost (task #290)

Serves NFR-PRF-02, FR-STR-10, US-11..13, C-06; ADR-0019 (report only, hosted sitting owed), ADR-0010. Widget from task #288 at main `f8eae78`. Spec: `bench/editor-latency/tests/nfr-prf-02-sq-widget.spec.ts`; `query` is mocked in the Tauri stub, so no figure includes the query's run time.

**Basis.** 2026-12-25, this 4-CPU Linux container, shared with other work (load average 6.4 to 9.0), headless Chromium 159.0.8154.112, R = 16.70 ms, not gate-eligible. The bare-contenteditable positive control passed in both runs (99.7 to 100.0% on time). Figures are strict / swept cadence. "To paint" is measured in the page to the task after the next frame; key latency is Event Timing (8 ms steps).

### 100-row cached draw (500 cells, inside the view update), 500 keys per cadence

| | Leaving the fence (draws the table) | Revealing the source (no draw) |
|---|---|---|
| On time (bar 95%) | **53.6% / 59.6%, FAIL** | 95.6% / 93.8% |
| Key latency p50 / p95 / max | 24/32/48 and 24/32/56 ms | 16/24/48 ms, both |
| To paint p50 / p95 / max | 24.0/32.4/46.7 and 24.4/31.9/41.6 ms | not measured |
| p95 frames | 2 / 2 | not recorded |
| Longest frame | 33.4 / 33.4 ms (whole run) | |

### 500-row fresh draw (2500 cells, drawn in the reply's task)

The widget draws a fresh answer directly when the reply arrives. Its `setTimeout` deferral applies only to a cached answer of more than 500 cells, and **that path is not measured here**.

| | Strict | Swept |
|---|---|---|
| First paint, answer to paint p50/p95/max (n=50) | 51.7/74.5/76.1 ms | 70.6/87.3/149.9 ms |
| Longest frame, release to paint (re-run below) | 116.7 ms | 116.7 ms |
| Key sent as the answer arrives: landed inside the draw | 47/50 | 49/50 |
| Its latency p50/p95/max; on time | 48/72/72 ms; 6.0% | 56/80/136 ms; 0.0% |
| Typing, one redraw a second (56 / 61 redraws, 500 keys) | 94.0% INDETERMINATE | 85.4% FAIL |
| Its latency p50/p95/max; longest frame | 17/25/64 ms; 50.0 ms | 17/33/120 ms; 116.7 ms |
| Typing, same place, no redraw (comparison) | 96.0% INDETERMINATE | 88.6% INDETERMINATE |

An earlier run the same day (load 6.8 to 7.8, without the no-redraw arm) read first paint p50/p95 64.5/89.5 and 70.5/95.1 ms (its longest-frame figures included the note opens and are dropped), 0.0% on time for the colliding key on both cadences, and typing with redraws 91.8% INDETERMINATE and 84.2% FAIL.

**Re-run after review and the merge of main `2acb2ec`** (same day, load 10 to 15, so much slower; the longest frame now covers only each release-to-paint window). Cached draw: 32.4% / 35.6% on time, FAIL; to paint p95 39.5 / 40.4 ms; longest frame 50.0 / 33.5 ms. Fresh draw: answer to paint p50/p95 91.5/126.6 and 99.0/140.4 ms; colliding key 0.0% on time on both; typing with redraws 70.6% / 49.4% and with no redraw 80.8% / 56.0%, all FAIL. The controls were not re-run (`--no-deps`), so these confirm that the scenarios run and are not read as measurements. The other figures in the tables above are from the earlier runs.

### Findings (owner: vue-frontend-dev; the widget is unchanged by this task)

1. **Breach: the 100-row cached draw is late.** At the inline bound (`DRAW_INLINE_CELLS` = 500) the key that leaves the fence misses the first frame about 4 times in 10. `DRAW_INLINE_CELLS` is too high on this container; options are a lower bound, chunking or virtualising. Reproduce: `cd app && npm ci && npm run build:bench`, then `cd ../bench/editor-latency && npm ci && npx playwright test --project=scenarios -g "sq-cached-100"`.
2. **Breach: the 500-row draw blocks a key that meets it.** It runs outside any key's view update (in the reply's task), but it is one task of about three to five frames. Chunking or virtualising would be needed. Same command with `-g "sq-fresh-500"`.
3. **Not attributable to the widget:** typing with the table merely in view also reads under or barely over 95% here (96.0% / 88.6%), so the typing-average rows above mix load with draw cost. They need the quiet or hosted re-run.

### After the chunked draw (task #309)

Serves NFR-PRF-02, FR-STR-10, US-13. A result over 50 cells (`DRAW_INLINE_CELLS`) now shows its header and reserved room at once, and its rows are appended in chunks of about 5 ms, each after a painted frame (`app/src/editor/queryDraw.ts`). A redraw over a shown result is built behind it and swapped in whole. Rows are not virtualised.

**Basis.** 2026-12-25, the same container, headless Chromium 159.0.8154.112, R = 16.70 ms, not gate-eligible. "Before" is main `e4f2a65` run by the author of the change in the same session (load 3.5 to 10.4); "after" is this branch (load 3.3 to 6.9). Load differed, so read each pair as a direction, not a ratio. Figures are strict / swept. The harness changed with the widget: the assertion that the 100 rows are there inside the key's own view update now waits for them, and two figures were added (time to the last row; a key at a random moment of the draw).

| | Before | After |
|---|---|---|
| Cached 100 rows: key leaving the fence, on time | 25.6% / 74.2%, FAIL | 99.4% / 98.6%, INDETERMINATE (an earlier after run: 99.8% / 99.4%, PASS) |
| Its latency p95 | 48 / 32 ms | 24 / 24 ms |
| Cached 100 rows: key to the last row painted, p50 | within the first paint | 65 / 75 ms |
| Fresh 500 rows: answer to first paint, p50/p95 | 58/92 and 71/102 ms | 18/28 and 18/27 ms |
| Fresh 500 rows: answer to the last row painted, p50/p95 | within the first paint | 602/703 and 604/750 ms |
| Key sent as the answer arrives, on time | 0.0% / 2.0% | 100.0% / 96.0% |
| Key at a random moment of the draw, on time (n=50) | not measured | 94.0% / 78.0% |
| Typing, one redraw a second, on time | 90.8% / 75.4%, FAIL | 97.4% / 91.4%, INDETERMINATE |
| Typing, same place, no redraw (comparison) | 92.0% / 82.0% | 98.2% / 94.8% |

In these "after" runs the harness drew the cached table 30 times before the scored keys (for the time to the last row), so that arm was warmed; the harness now takes those draws after the scored keys, and prints the E0 verdict for the mid-draw key. The figures above predate both changes.

**What is left.** A 500-row table takes about 0.6 s to fill, because each chunk lays out the whole table so far (at 400 rows one batch of five is a whole chunk). A key that meets the draw is not reliably at 95% on the swept cadence, and typing with that table merely in view is itself at 95 to 98% here. A quiet or hosted sitting decides (ADR-0019); if it still fails, virtualising the rows is the next step.

### After row windowing (task #319)

Serves NFR-PRF-02, FR-STR-10, US-13. A table of more than 30 lines now draws only the lines in view, six beyond each edge and the line that holds the tab stop (`app/src/editor/queryWindow.ts`); the chunked draw of #309 fills that window and no more. In the harness, "all rows painted" now means the window is filled.

**Basis.** 2026-12-25, a shared container (4 CPUs) with other work running, headless Chromium 159.0.8154.112, R = 16.70 ms, not gate-eligible. Figures are strict / swept; the load average is the one each scenario prints at its end. "Final" is this change after review. "Reviewed" is `214900b`, the head the code review read, run alternately with it in the same session. "Reviewer" is the code review's own run of `214900b`.

| On time unless said | Final | Reviewed | Reviewer |
|---|---|---|---|
| Cached 100 rows: key leaving the fence | 99.8% / 99.8%, PASS (load 2.0) | 99.6% / 99.8%, PASS (load 2.5) | 98.0% / 97.2%, INDETERMINATE (load 3.6) |
| Fresh 500 rows: key at a random moment of the draw (n=50) | 90.0% / 92.0% (load 3.6) | 82.0% / 94.0% (load 4.1) | 80% / 90% (load 4.2) |
| Typing, one redraw a second | 98.6% / 97.4% (load 3.6) | 92.8% / 99.8% (load 4.1) | 98.2% / 96.8%, INDETERMINATE |
| Typing, same place, no redraw | 99.4% / 94.4% (load 3.6) | 94.0% / 97.6% (load 4.1) | not given |
| Key sent as the answer arrives | 94.0% / 96.0% (load 3.6) | 70.0% / 82.0% (load 4.1) | not given |

Earlier runs on this branch show the spread: cached 100 rows 94.2% / 94.4% at load 6.1; mid-draw key 96.0% / 96.0% at load 2.1 to 5.2, and 92.0% / 72.0% at load 3.8 to 5.7. That 96% did not reproduce.

**What is left. NFR-PRF-02 stays open.** The mid-draw key is not reliably at 95% on this container, and the figures move with its load. A quiet or hosted sitting decides (ADR-0019).
