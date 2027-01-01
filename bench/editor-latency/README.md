# bench/editor-latency

The NFR-PRF-02 budget harness, per **architecture.md §9.3** ("NFR-PRF-02: what is measured"). Task #11 (P1/test), owned by test-engineer. Serves NFR-PRF-02 · NFR-PRF-08 (once wired in CI) · US-35 · C-06.

## The definition (rule E0), not this harness's to redefine

"Keystroke to paint <= 16 ms at p95" cannot be met at 60 Hz by any editor, so the requirement is read as a frame budget: **at least 95% of keystrokes are painted in the first display frame after the keystroke, in every scenario, in a 5,000-line note.**

Rule E0 (header of `tests/measure.ts`; selected empirically from `record/`): for each trusted keydown at time `t`, `ts_j` is the last rAF timestamp at or before `t`, `D = ts_j + 2R` (`R` = median rAF delta over 120 frames, measured per run), and `ETend` is the maximum `startTime + duration` of the key's keydown/keypress/beforeinput/input Event Timing entries (time window `[t, t+4 ms]`, keyup excluded). The key is **late iff `ETend > D`**.

- **Validity:** R is measured again at the end of each case and a move over 5% rejects it. A run with `R < 16 ms` or `R > 17 ms` is not a gate figure; above 60 Hz the deadline is another one and no verdict is given (see *Refresh rate* below).
- **Absent key:** no entry means presented in < 16 ms; scored on time, counted as "on time by absence", worst margin `D - t - 16` printed.
- **Per-key invariants (rejects the run, naming the key index):** a key with any entry must have its keydown entry; its entry ends lie within 8 ms of each other. The widest spread of the run is printed (limit 8).
- **Verdict:** shares of on-time keys at threshold shifts -4, 0, +4 ms. PASS iff the -4 share meets the bar, FAIL iff even the +4 share misses it, else INDETERMINATE (not a pass).
- **Warm-up: none** (`warm-up 0` is printed); every key counts.
- Event Timing is Chromium/WebView2 only and `duration` is rounded to 8 ms. Headless Chromium output is labelled "not gate-eligible".

## Structure (Playwright projects, workers 1)

| Project | File | Contents |
|---|---|---|
| `unit` | `tests/measure.unit.spec.ts` | pure E0 functions, each run on the direct import and on the `new Function` round trip the page uses; invariant tests |
| `controls` (depends on `unit`) | `tests/nfr-prf-02-controls.spec.ts` | positive bare contenteditable (strict and phase-swept, 300 keys, >= 99% on time); negative (busy-wait in the input handler) and render2 (busy-wait in a queued rAF), each over both cadences, 100 keys, >= 95% late; mutation (`isLate -> false` must turn both negative arms red); graded 1.5R (reported, not gated) |
| `subject` (depends on `controls`) | `tests/nfr-prf-02-subject.spec.ts` | the real editor build, 5,000-line note, caret at start / middle / end (asserted, not assumed), 500 keys per cadence (strict and swept), >= 95% on time and PASS on both cadences |
| `scenarios` (depends on `controls`) | `tests/nfr-prf-02-scenarios.spec.ts`, `tests/caret.ts` | task #61: the other five §9.3 scenarios (table cell, link-dense paragraph, Enter mid-note, Backspace across a bold delimiter, split-preview typing) and the fixture loaded as CRLF and as BOM+CRLF. Each: 500 keys per cadence, a fresh document per cadence, the caret placed by a real click and asserted. Report only |
| (same project) | `tests/nfr-prf-02-sq-widget.spec.ts` | task #290: the fenced `sq` block widget with a mocked `query`: a cached 100-row x 5-column draw (the key that leaves the fence; the rows follow in chunks, task #309; only the window of a long table is drawn, task #319), and a 500-row x 5-column answer arriving (first paint, a key sent as it arrives, typing under one redraw a second and with none). Report only (ADR-0019) |
| `real-ipc` (depends on `controls`) | `tests/nfr-prf-02-real-ipc.spec.ts` | task #61: mid-note typing in bursts (25 keys, then a pause that puts the 1 s autosave at the next burst), in two arms: the instant stub, and **real serat-app** behind a loopback bridge (`crates/serat-app/examples/editor_ipc_bridge.rs`). Asserts the real saves landed (the note on disk is the fixture plus exactly the typed characters) and prints the bridge's own p50/p95/max per command. Needs the bridge binary. Report only |
| `theme` | `tests/theme-cost.spec.ts` | task #369: what a theme switch costs on the 5,000-line note, and the ground of the first painted frames with a forced theme. About 30 s, no controls dependency. Report only |
| `strip` | `tests/strip-layout.spec.ts` | task #410: the crowded status strip (index-state-copy.md, acceptance cases 1, 3, 4, 5 and 7, and short windows, among them components.md's checks for the two list panels); and in the same small windows the collapsed side panes (#412) and the keyboard scrolling of the settings and not-saved panels (#417), the unavailable index item and its panel (#394), and Esc in the overlays (#419); on the committed bundle with a mocked backend. Not a budget: it asserts, and ci.yml's `strip-layout` job gates on it. Cases 2, 6 and 10 are not covered here, and WebKitGTK is checked by hand |

**Coverage (task #61).** Subject: 3 of the 8 §9.3 scenarios (start, middle, end typing). Scenarios: the other five and the two fixture variants. Real-IPC: the save/index round trip through a real `serat-app`. **Still not covered:** the real Tauri transport between the webview and Rust (WebView2's message channel and the custom-protocol serialisation are not in any figure), WebView2 itself (headless Chromium is the same engine, not the same process or compositor), and the reference machine. A PASS here is not a PASS of NFR-PRF-02 until that run exists; every line says so.

**Comparability.** The stub's `save_patch` now answers a plausible `FileWritten` (a fake success) instead of `null`, so subject-arm figures from before task #61 and after it are not strictly comparable: a save that fires while typing now takes the editor's success path.

**The IPC bridge is a write-capable server and is locked down** (task #61 review): a per-run random token printed on its READY line and required in `x-serat-bridge-token`; the `Host` header must be `127.0.0.1:<port>`; CORS only for a loopback `http://127.0.0.1:<port>` origin, never `*`; and the vault root must be inside the system temp directory.

**Known harness limits.** Keys that CodeMirror handles in its own `keydown` keymap (Enter, Backspace) raise no native `input` event, so those scenarios run with `expectInputs: false`; the per-key invariants still demand the keydown entry. The Backspace scenario grows a bold span to 520 characters first (unmeasured), steps over the closing `**`, and measures 500 Backspaces: the first two cross the delimiter, the rest delete inside what is then plain text. Re-opening the same note path through `__seratBenchOpenNote` does not reset the buffer, so a cadence that mutates the text reloads the page.

## Run it

```
npm ci                             # Chromium is pre-provisioned at /opt/pw-browsers/chromium (PW_CHROMIUM_PATH overrides); do not run playwright install
npx playwright test --project=subject    # THE GATE: unit, then controls, then subject; a failing control skips the subject
npx playwright test --project=controls   # unit + controls only
npm test                                  # bare: runs every project
npx playwright test --project=strip       # task #410: status-strip layout on crates/serat-app/webview; no bench build needed
npx playwright test --project=theme       # task #369: theme-switch cost and first-frame ground, about 30 s, report only
```

`--no-deps` skips the controls; never use it for a gated run (a `-g` filter does not bypass them). The subject needs a bench build:

```
SERAT_BENCH_DIST=<checkout>/app/dist-bench SERAT_SUBJECT_LABEL=<name> [SERAT_DUMP_DIR=<dir>] npx playwright test --project=subject
npx playwright test --project=scenarios          # same environment; about 26 minutes on a hosted runner (estimated), longer on a loaded machine (SERAT_GLOBAL_TIMEOUT_MS)
cargo build --example editor_ipc_bridge -p serat-app
SERAT_IPC_BRIDGE=<target>/debug/examples/editor_ipc_bridge npx playwright test --project=real-ipc
```

`npm run build:bench` (in `app/`) is on main (`app/package.json`). CI runs this exact sequence in the report-only `editor-latency` job (task #60; headless Chromium is not gate-eligible, so it never gates); without a build the subject fails loudly with the build command. `SERAT_DUMP_DIR` receives per-key JSON; `node record/subject-report.mjs <files>` summarises it. A subject run takes about 20 minutes (3 positions x 2 cadences x 500 keys at 100 ms).

Do not read a red subject test as "the editor is over budget" unless the controls passed in the same run on the same machine.

## In a WebView2 window (task #480)

Serves NFR-PRF-02, NFR-PRF-08; ADR-0019. Architecture §9.3 asks for a WebView2 run on the reference machine before the budget is signed off. The harness does that in `bench/webview2-host`, a window holding a WebView2 and nothing else.

**How it attaches.**

The bare window passes `--remote-debugging-port` to WebView2 itself, through wry, and names its own new data folder. Giving any browser argument replaces all of wry's defaults (0.55.1, `create_environment`: `--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection` and `--autoplay-policy=no-user-gesture-required`), so both are given again; a test in the host fails when `Cargo.lock` moves to another wry. The harness waits for the host's own page before it evaluates anything. The `attach` project checks on Windows that the window has the port, wry's arguments and a 1280x720 viewport, and prints R.

**Record: WebView2's own variable does not give a port.** `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` (the loader's variable; Microsoft documents its value as added to the program's arguments) was tried from outside on a hosted runner (2027-01-01, WebView2 158.0.4370.61, wry 0.55.1, run 53210621933): with a data folder of its own, with none, and not elevated. In all three the browser's command line had wry's arguments and no `--remote-debugging-port`. So it is not a matter of administrator rights. It did reach a developer's computer in September 2026 (F-393, F-423), with another runtime. Nothing here depends on it, and the probe is no longer run.

**Why not Serat itself.** The shipped `serat.exe` gives no browser arguments and so cannot be attached to. Architecture §9.3 (*The run on the reference machine*) rules part B: a second program, `serat-attach`, built from the same commit with one more argument (task #486). It is not built yet, so this harness has part A only and **no run of it is NFR-PRF-02's gate figure**.

**What a run here shows.** The bench build of the editor, in the installed WebView2 runtime, with its real compositor and the display's refresh rate, set up by the same wry version with its default arguments, driven through the browser's input pipeline.

**What it does not show.** Anything of Serat around the editor: Tauri's IPC transport and its initialisation scripts, the content security policy, the shell's window options, the indexer and other work of the app's process running beside the typing, and the shipped (non-bench) bundle. `real-ipc` reaches a real `serat-app` over loopback HTTP, as in Chromium, not over Tauri's transport.

**Run it** (Windows; no browser download):

```
cargo build --release -p webview2-host
(cd app && npm ci && npm run build:bench)
cd bench/editor-latency && npm ci
SERAT_WEBVIEW2_HOST=<target>/release/webview2-host.exe npx playwright test --project=attach
SERAT_WEBVIEW2_HOST=... SERAT_BENCH_DIST=<checkout>/app/dist-bench npx playwright test --project=subject
```

`scenarios`, `real-ipc` and `margins` run the same way. Without `SERAT_WEBVIEW2_HOST` the harness is the Chromium one, unchanged.

**Conditions.** A 1280x720 viewport must fit on the screen (checked for every window). The windows stay on top; do not cover or use them.

**Refresh rate.** R is measured from 120 frames before each case and again at its end; a move over 5% rejects the case. R, F and the deadline in ms are on every result line. At R >= 16 ms, D = ts_j + 2R. On a screen faster than 60 Hz (R < 16) the run is **reported and neither passes nor fails**: the shares are given by D = ts_j + R + 16.7 ms (the 60 Hz limit, as ruled) and, beside them, by the first frame of that screen, ts_j + 2R, which is an upper bound because a key with no Event Timing entry counts as on time. The owner has not chosen between the two, and the PRD does not yet word either. The late control arms block 2.2 F (graded 1.5 F) and are still asserted; the positive control and the subject are not. A run with R > 17 ms is not a gate figure.

**Without the scroll margins** (`--project=margins`, report only, run last): end of the note, strict, 500 keys, with the bottom padding of `.cm-content` set to 0 in the editor's shadow root, so that the caret's line stays flush with the lower edge. It says `NOT REPRODUCED` when the line is not within 1 px of it. In headless Chromium 159 in the development container (load average about 20, so no figure of it is a measurement) it stalls: p95 369 to 381 frames to paint and 28 to 35% on time, against 2 to 3 frames and 42 to 49% for the end of the note as shipped in the same minutes.

**On a hosted runner:** dispatch `budgets.yml` with `webview2_latency` on (`webview2_attach_only` stops after the controls). Report only.

## Numbers

Quiet re-run 2026-11-24 (task #147): `docs/05-testing/reports/nfr-prf-02-quiet-rerun-2026-11.md`. The Tauri stub in `tests/subject.ts` now supplies `window.__SERAT_BOOT__` (a vault), because the shell hides the editor behind "No vault open" without one, and answers `mark_first_paint`, `mark_vault_usable` and `resolve_links` with a number, a number and an array; figures from before this change are not strictly comparable. The IPC bridge example could not be built with `--release` when that report was written (serat-app's `TEST_HOOKS` const assertions); `CARGO_PROFILE_DEV_OPT_LEVEL=3` gave an optimised build with debug assertions. Task #172 fixed that: see "Timing `save_patch` as shipped" below.

See `docs/05-testing/` reports and the task #11 hand-off; headless Chromium in the development container, R = 16.70 ms. Not gate-eligible until reproduced on the reference machine.

## Timing `save_patch` as shipped (task #172)

The bridge builds in the shipped `release` profile (no debug assertions, `opt-level=3`) with one extra feature:

```
cargo build --release --features bench-bridge --example editor_ipc_bridge -p serat-app
node record/save-patch-probe.mjs <target>/release/examples/editor_ipc_bridge [saves=60] [gap_ms=1000]
```

`bench-bridge` exists because the example's dev-dependencies turn `test-hooks` on for serat-index and serat-vault, which serat-app's const assertions refuse in a release build; the feature is the one named exception and it turns on serat-vault's inert `phase-timing`. It is for the example only: the `serat` binary does not compile with it (`crates/serat-app/src/main.rs`), CI's `serat-app-release-guard` job and `crates/serat-app/tests/release_guard.rs` prove the guard still fires and the binary still refuses. A plain `cargo build --release -p serat-app` is unchanged.

With phase timing on (any debug build of the bridge, and `--features bench-bridge`), the bridge's `/stats` carries one `save_patch.phase.NN.<name>` entry per phase of the `save_patch` call, in call order, and the probe prints them. Without it nothing is recorded and the marks compile to nothing. The probe is the method of #147's 60-save probe (5,000-line note, one-character patch each second) without strace. The release bridge still has `test-hooks` code compiled in (the vault's `with_platform`, the index's progress-handler seam); none of it is on the save path. Figures: `docs/05-testing/reports/save-patch-bridge-release-2026-11.md`.

## History

`record/` holds the rule-selection recordings and analyzer that led to E0 (rules A, B, C, D were rejected on recorded frames).
