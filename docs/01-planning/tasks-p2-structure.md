---
project: Serat
artifact: P2 task list
phase: 01-planning
owner: lead
---

# P2 — Structure: types, SQ, writable tables — Task List

**Gate (charter §Milestones):** every Dataview query (DQL) in the owner's vault expressible in SQ; a cell edit survives the hostile tests (concurrent edit, undo/redo, crash mid-write); a phrase inside a PDF findable from the note search box. Protocol: `docs/05-testing/p2-gate-protocol.md` (task #238, merged 7cf7d77). Plan: `docs/01-planning/plan-p2-structure.md` (#231).

**Entry decision (owner, 2026-12-25, D1):** P2 design work, theming tasks and #230 start with the P1 gate not yet run; implementation that changes the editor or the write path (workstream C) waits for the owner's week in the vault. Same precedent as P0→P1. On 2026-12-31 the owner allowed work on the editor and on how Serat saves to go ahead before that week, except cell editing (`status-p2-structure.md`, item 15).

**Decisions in force (owner, 2026-12-25):** D1–D7 as the plan §8 records them; the Dataview export (D2) is owed by the owner before M1 closes. **And of 2026-12-31 (#362):** `status-p2-structure.md`, *Owner decisions recorded during P2*, items 8 to 13.

**Requirements in scope (47; 43 at kickoff, then FR-BIN-20, and FR-STR-12, FR-LNS-06 and the part of FR-LNS-05 they read by owner decision 2026-12-31, #362; PRD v1.23 finds that part is the whole row):** FR-VLT-06/12 · FR-EDT-04/05/06/08/09 · FR-NAV-03/05/08 · FR-STR-01/02/04/05/06/07/08/09/10/12 · FR-VIW-01/05/06/07/08 · FR-BIN-04/05/06/07/08/09/10/13/14/19/20 · FR-LNS-05/06/08/09 · FR-PLT-05 · NFR-PRF-05/09 · NFR-SEC-03 · NFR-REL-03 · NFR-USE-03 · NFR-MNT-03.
**Stories:** US-02, US-03, US-05, US-09..15, US-18..23, US-26, US-28, US-29, US-38, US-43. **ADRs:** 0001, 0002, 0003, 0004, 0005, 0008, 0010, 0016, 0017, 0018, 0019, 0020 (+ new ones from #232, #234, #235). Each row's FR/NFR IDs are on the shared task list and in the plan §4; the design tasks' IDs: #232 FR-STR-01/02/04/05, #233 FR-STR-06..10 and NFR-PRF-05, #234 FR-VIW-05..08, FR-EDT-08, FR-VLT-06, NFR-MNT-03, #235 FR-BIN-04..10/19, FR-NAV-08, NFR-SEC-03, NFR-REL-03, NFR-PRF-09, #230 NFR-USE-02/03.

**Working rules:** as P1 (`tasks-p1-editor.md`): one worktree per teammate; branch `task/p2-<nn>-<slug>` from `main`; lead merges only after code-reviewer approval and the full local gate, and a merge is done only when its hosted `ci` run on `main` passes (since #337); every gated merge pushes to `main` and `claude/great-mccarthy-jywddn`; nobody commits another teammate's work; numbers continue the permanent scheme (#230 and #231 predate this list).

| # | Subject | Owner | Depends on | Status |
|---|---|---|---|---|
| 219 | `[P2/design] Linux cold start: split s_shell with marks, then the webkit2gtk bootstrap and the post-paint tree listing` (RISK-016) | architect (as in the P1 list; implementation tasks open after the ruling) | D5: after M2 | pending |
| 227 | `[P2/design] Theming study` | frontend-designer | — | **merged** 6636af3 (in the P1 list too) |
| 230 | `[P2/impl] Move overlays, viewers, status strip and pane chrome onto token roles; fix the three light-theme AA failures` (theming task 2) | vue-frontend-dev | — | **merged** 3fb4da6 |
| 231 | `[P2/lead] P2 plan` | lead | — | **merged** aefca55 |
| 232 | `[P2/design] Type-note format, registry reload rule, 001_init.sql additions and INDEX_VERSION 14` (A.1) | architect | — | **merged** c0dc55f (ADR-0021; re-authored as task/p2-232-type-notes-r) |
| 233 | `[P2/design] grammar/sq.ebnf, grammar/lowering.md, grammar/conformance.md` (B.1) | architect | — | **merged** 024dd14 (ADR-0022; 59 conformance cases after #245) |
| 234 | `[P2/design] Field patch contract: range, base hash, stale refusal, append order, view-write echo, unified undo, RISK-001 ruling` (C.1) | architect | — | **merged** f0b9e98 (ADR-0008 Amendment 1) |
| 235 | `[P2/design] contracts/extractor.rs, cache layout, format-parser placement, orchestrator ruling, format order` (D.1) | architect | — | **merged** 8626075 (ADR-0024; rebased as task/p2-235-extractor-contract-r2) |
| 236 | `[P2/req] FR-STR-01 kinds and coercion-failure criterion; US-09/US-10 checked` (A.2) | product-analyst | 232 | **merged** ff9757b (PRD v1.16) |
| 237 | `[P2/test] Dataview corpus intake and the conformance runner skeleton` (B.6, B.3) | test-engineer | D2 export, 233 | pending (D2 export still owed) |
| 238 | `[P2/test] P2 gate protocol` (§6) | test-engineer | 233, 234 | **merged** 7cf7d77 |
| 239 | `[P2/design] Dark token set and theme-matrix contrast table` (theming task 1) | frontend-designer | — | **merged** 318b8c5 |
| 240 | `[P2/impl] Type registry, inline-field indexing with the fence exclusion, typed coercion, schema additions, INDEX_VERSION 14` (A.3) | rust-core-dev | 232, 236, 245 | **merged** 22e5f25 (PR A inline fields + PR B type registry, re-authored as task/p2-240-inline-fields-types-r; M1 reached) |
| 241 | `[P2/design+impl] Review and accept ADR-0018, then FR-VLT-12 online-only files` (F.2) | architect, then rust-core-dev, tauri-app-dev and vue-frontend-dev (each records its ADR-0018 objections first) | D7: after M1 | part 1 **merged** 0e00f92 (ADR-0018 accepted pending role objections; briefs A/B/C); part 2 started: brief A is #268, blocked on the #270 schema ruling |
| 242 | `[P2/test] NFR-PRF-05 and NFR-PRF-09 budget jobs (ADR-0019)` (F.4) | test-engineer | 233, 235, 240 | **merged** 1f10cb6 (22 gated rows, 0 owed after #297 PR 2; `sq-lowering-diff` job; hosted figures: status, refresh 10) |
| 243 | `[P2/lead] P2 kickoff docs: decisions D1–D7 recorded, this list, the status file, charter gate wording` | lead | 231 | **merged** 67ec666 |
| 244 | `[P2/impl] Extractor sandbox spike: Linux syscall filter and memory cap, Windows job object, macOS sandbox for the extraction child` (NFR-SEC-03; from ADR-0024) | rust-core-dev | 235 | **merged** 5193780 (Linux seccomp + rlimit child, three-OS table, spawn cost; re-authored -r; follow-ups #255–#262) |
| 245 | `[P2/design] ADR-0021 Amendment 1 (task-line fields, bracketed grammar, inferred dates, quoted scalars, stale mark), ADR-0008 A1 narrowed for views, ADR-0022 touch` (from the #240 implementability review and PRD v1.16) | architect | 233, 236 | **merged** 7a53c3b |
| 246 | `[P2/req] PRD v1.17: HTML-block and link exclusions, quoted scalars, fields.on_task, Dataview claims corrected, cell-edit write path blocked on two-pane undo` | product-analyst | 245 | **merged** 9166b56 |
| 247 | `[P2/test] vitest job in ci.yml on ubuntu and Windows (gate.needs)` (NFR-MNT-01, NFR-USE-03, FR-EDT-08, US-14, US-38; ADR-0019, C-06; prerequisite of the #238 gate protocol) | test-engineer | 238 | **merged** 14dcf9e (re-authored -r) |
| 248 | `[P2/lead] Status refresh 2 and task list at 7a53c3b; plan F.4 corrected` | lead | — | **merged** 16e7038 |
| 249 | `[P2/impl] Install the dark token blocks and set color-scheme and accent-color` (theming task 6) | vue-frontend-dev | 239 | **merged** b4820f7 |
| 250 | `[P2/test] Theme-matrix contrast test over every theme block and the no-literal-colour guard` (theming task 3) | test-engineer | 249 | **merged** 18bf684 (allowlist empty; dead P0 aliases deleted) |
| 251 | `[P2/impl] One links row per occurrence inside nested list items` (pre-existing, seen in the #240 review) | rust-core-dev | 240 | **merged** b5cf0fd (INDEX_VERSION 15) |
| 252 | `[P2/design] ADR-0021 .fff and quoted-checkbox text; §4.6 version 14 status; #240 implementation readings` | architect | 240 | **merged** 4d737e7 (with #255) |
| 253 | `[P2/impl] Persisted [ui] theme setting, window theme at launch, get/set ui theme IPC` (theming task 4) | tauri-app-dev | 249 | **merged** f72e522 (re-authored -r; Linux System re-reads the portal; in-app notice for bad values is #263) |
| 254 | `[P2/impl] Theme mode switch: store, palette command theme.cycle, status-strip control` (theming task 5) | vue-frontend-dev | 253, 264 | **merged** f1ddcac |
| 255 | `[P2/design] ADR-0024 Amendment 1: extractor input as bytes on stdin, FailureKind::SandboxViolation` (from #244) | architect | 244 | **merged** 4d737e7 (with #252) |
| 256 | `[P2/impl] serat-extract supervisor and extraction cache on the sandboxed child` (D.2) | rust-core-dev | 255 | **merged** b8438cf (limits in the cache header; no fsync, a damaged entry is a miss; `extract` runs on the caller's thread, so #260 enforces the cap of four) |
| 257 | `[P2/impl] PDF worker, then one task per format in the D6 order` (D.3) | rust-core-dev | 256 | **merged** f745f7d (re-authored -r) |
| 258 | `[P2/impl] Windows confinement: AppContainer plus job object` | rust-core-dev | 256 | in progress (needed for gate clause 3 on Windows; proven by a hosted run) |
| 259 | `[P2/impl] macOS confinement including a memory limit` | rust-core-dev | 256 | pending (needs a macOS run) |
| 260 | `[P2/impl] Extraction queue in serat-index (ADR-0024 decision 4)` (D.4) | rust-core-dev | 256, 240 | **merged** d3e465d |
| 261 | `[P2/impl] Index status shows extraction off and why` (FR-BIN-10) | tauri-app-dev, vue-frontend-dev | 256 | **merged** 7a05992 (with #306) |
| 262 | `[P5/release] Ship and sign the extraction worker binaries` | release-engineer | 257 | pending (P5) |
| 263 | `[P2/impl] Settings-file problems reach the user in-app (strip notice), not only stderr` (from the #253 review) | tauri-app-dev, vue-frontend-dev | 253 | **merged** e604d39 (re-authored -r2) |
| 264 | `[P2/design] Status-strip theme control spec and components.md row` (theming task 5 gap) | frontend-designer | — | **merged** e4d7292 |
| 265 | `[P2/design+impl] Pre-paint theme: an enum-chosen init script sets data-theme before the first frame` (study §2.3 layer 3; from the #254 review) | tauri-app-dev, architect | 253, Linux probe (study task 8) | pending |
| 266 | `[P2/test] TC-031 over the benchmark vault, registry reload within one second, coercion table` (A.4) | test-engineer | 240 | **merged** 1bc9525 |
| 267 | `[P2/impl] New crate serat-sq: lexer, parser, typechecker, codegen to exactly one statement with a plan` (B.2) | rust-core-dev | 233, 240 | **merged** 6263101 (re-authored -r; 62 run / 32 refused conformance cases) |
| 268 | `[P2/impl] FR-VLT-12 brief A: VaultError::NotLocal, path-only rows, indexing never hydrates` (ADR-0018; #241 part 2) | rust-core-dev | 270 | **merged** c44a127 (Windows case cfg-gated, unrun) |
| 269 | `[P2/lead] Status refresh 3 and task list at 22e5f25` | lead | — | **merged** c4bffea |
| 270 | `[P2/design] ADR-0018 item 6 DDL (`local` with CHECKs on notes), INDEX_VERSION 15` | architect | 252 | **merged** e67dc7d (INDEX_VERSION 16) |
| 271 | `[P2/req] PRD v1.18: extractor input cap under FR-BIN-05, allow-list digest rule under NFR-SEC-03` | product-analyst | 255 | **merged** 45f90c5 |
| 272 | `[P2/test] FR-STR-05 range-scan bench: a typed range over 10,000 notes is an indexed scan under 100 ms (budgets.yml)` | test-engineer | 267 | **merged** eeb86a3 (re-authored -r) |
| 273 | `[P2/design] SQ grammar gaps from the #267 implementation; ADR-0022 update; ADR-0021 Amendment 2 (tasks.due holds a Date or nothing)` | architect | 267 | **merged** fdc5ad8 (re-authored -r) |
| 274 | `[P2/impl] FR-VLT-12 brief B: IpcError::NotLocal, hydrate on explicit open, local fields, IndexStatus.not_local, asset-scheme and .gitignore leaks closed` (ADR-0018 :317) | tauri-app-dev | 268 | **merged** 3d31cd0 (re-authored -r; adds the serat-app clippy rule: no raw std::fs reads or copy outside the documented allow) |
| 275 | `[P2/impl] FR-VLT-12 brief C: webview shows not-local files and offers the download (hydrate)` | vue-frontend-dev | 274 | **merged** 35a106b (re-authored -r; ADR-0018 amendment 2418aed) |
| 276 | `[P2/impl] SQ executor: statement types in serat-core, execution in serat-index on read connections, serat-app composes; link binding, unresolved-link report, cost estimate, expensive refusal, staleness check` (B.2 second half) | rust-core-dev | 267 | **merged** 7c05ae6 (warn above 200k estimated lookups, refuse above 5M) |
| 277 | `[P2/impl] tasks.due accepts only Date values; INDEX_VERSION 17` (ADR-0021 Amendment 2) | rust-core-dev | 273 | **merged** 9ed113b |
| 278 | `[P2/test] SQ conformance runner over grammar/conformance.md, one-statement pin, depth-cap pair, CI job` (B.3 without the D2 corpus) | test-engineer | 267 | **merged** 97c8f3b (71 run, 37 refused, 4 warning, 9 provenance, 18 limit pairs; gates on ubuntu and Windows) |
| 279 | `[P2/req] PRD v1.19: SQ cost tiers, unresolved-link rule, the shapes NFR-PRF-05 binds` | product-analyst | 276, 281 | **merged** ca76bb1 (PRD v1.19) |
| 280 | `[P2/impl] serat-sq lowering: page by note id before pivoting when no filter, sort or group reads pivoted fields` (TC-036 untyped all-notes shape 79/128 ms) | rust-core-dev | 276 | **merged** 23ad002 (re-authored -r; with #282, #283) |
| 281 | `[P2/req+design] NFR-PRF-05 binds every shape except a full scan with a rollup before the limit above the warn tier; estimate-and-warn final for P2` (ADR-0022 Amendment 1) | architect | 276 | **merged** ff63299 |
| 282 | `[P2/impl] estimate() prices RollupPlan::tasks` | rust-core-dev | 276 | **merged** 23ad002 (with #280) |
| 283 | `[P2/impl] Unused grouped lets are dropped so an unused early rollup cannot exempt a query` | rust-core-dev | 281 | **merged** 23ad002 (with #280) |
| 284 | `[P2/design] contracts/extractor.rs: metadata fields, block offsets, the Encrypted kind's caching rule` (from the #257 review) | architect | 257 | **merged** 9363551 (ADR-0024 Amendment 2) |
| 285 | `[P2/impl] query Tauri command: QueryService per vault, off-thread run, QueryAnswer with anchors, cost and link warnings` (B.4) | tauri-app-dev | 276 | **merged** 4928d6c (re-authored -r) |
| 286 | `[P2/lead] Status refresh 4 and task list at ff63299` | lead | — | **merged** a13a180 |
| 287 | `[P2/impl] contracts/extractor.rs Done::meta with ceilings; the PDF worker fills it; the supervisor caches it` (ADR-0024 Amendment 2) | rust-core-dev | 284 | **merged** c48fbbd (re-authored -r) |
| 288 | `[P2/impl] Fenced sq block widget in the editor: compile and run through query, render per view kind, warnings and refusals inline, re-run on index://changed` (B.5) | vue-frontend-dev | 285, 289 | **merged** f8eae78 (spec pass b01b0f1; CSS-order fix fd76f2f) |
| 289 | `[P2/design] Query-block screen spec and index-state copy` | frontend-designer | 285 | **merged** 186957b (re-authored -r; one vitest flake on the first gate run → #300) |
| 290 | `[P2/test] Measure the fenced sq block widget's draw cost in bench/editor-latency (NFR-PRF-02)` | test-engineer | 288 | **merged** 779b9d0 (re-authored -r; BREACH: 100-row cached draw p50/p95 24/32 ms, 500-row first paint 52–87 ms, longest 133 ms; the draw itself, not load → #309) |
| 291 | `[P2/impl] Query block: sortable headers by kind, gallery view, #heading targets, sq fences inside lists and quotes` | vue-frontend-dev | 288, 289 | **merged** e4f2a65 (all eight items; callout fences and `#^block` targets → #308) |
| 292 | `[P2/impl] serat-extract-csv worker (D6 order 2): row-window blocks, sheet-range locators, header meta, delimiter sniffing, ceilings` | rust-core-dev | 287 | **merged** 7190f31 (re-authored -r; two main merges) |
| 293 | `[P2/design] Architecture upkeep: the two stale "streamed rows" lines; §9.3 query-block row` | architect | 285 | **merged** 9088bb6 (with #295) |
| 294 | `[P2/impl] serat-app starts and stops the extraction queue, cleans the cache, reports the extraction state in IndexStatus` (ADR-0024 decision 4) | tauri-app-dev | 260 | **merged** 5da659d (re-authored -r) |
| 295 | `[P2/design] ADR-0024 Amendment 3: the cache is asked first even with the worker absent or Off; Off sets aside the row; is_idle waits for every pending row` | architect | 260 | **merged** 9088bb6 |
| 296 | `[P2/impl] FR-VLT-12 brief C, UI half: online-only marks, not-local list, hydrate with progress and cancel then open` | vue-frontend-dev | 275 | **merged** 2acb2ec (three main merges for the bundle) |
| 297 | `[P2/design+impl] Rollup-sorted bound shapes breach NFR-PRF-05: ADR-0022 Amendment 2 (per-row gate exception; links index lever), then PR 1 schema and PR 2 lowering` | architect, rust-core-dev | 281, 242 | ruling **merged** 5a54305; PR 1 **merged** a0508f2 (INDEX_VERSION 18); PR 2 **merged** 10944bc (p95 folder-out 147→53, folder-in 207→37, type-in 146→6, sort-due 87→57, tasks-by-status 81→78 ms; hosted figures owed) |
| 298 | `[P2/req] NFR-PRF-05 for value, filtered and task rollup sorts: estimate-and-warn, reported not asserted; #301 precondition` (PRD v1.20) | product-analyst, architect | 297 | **merged** e89faa5 (PRD v1.20); ADR-0022 note **merged** d6d5503 (Amendment 2 accepted, NO-GO replaced) |
| 299 | `[P2/impl] Remove the hydrate: true arguments from asset_info and read_file once #296 opens through hydrate` (ADR-0018 item 10 amendment) | tauri-app-dev | 296 | **merged** c84e6c8 (re-authored -r; `Vault::hydrate` wrapper removed) |
| 300 | `[P2/test] vitest flake under load: typography.test.ts scanReveal saw no serat-code-line class on a docs-only gate` | test-engineer | — | **merged** b6263f1 |
| 301 | `[P2/impl] serat-index estimate() prices folder and link sources by their real row count` (architect finding from #298) | rust-core-dev | 297 | **merged** 39151c8 |
| 302 | `[P2/lead] Status refresh 5 and task list at 186957b` | lead | — | **merged** 476719b |
| 303 | `[P2/impl] Online-only files inside embeds, transclusions and previews: "Stored online only" marker with a Download action` (ADR-0018 brief C, not covered by #296) | vue-frontend-dev | 296, 304 | **merged** 65f93ac (split-preview probe cache; #312 rulings) |
| 304 | `[P2/design] Online-only file spec: cloud glyph, tree and list copy, hydrate progress (bytes only) and cancel, embed marker` (ratify or replace #296's provisional choices) | frontend-designer | 296 | **merged** de6222a |
| 305 | `[P2/design+impl] vault://hydrating carries total_bytes so the progress line shows size and remaining` (designer ask from #304) | tauri-app-dev, vue-frontend-dev | 275, 304 | **merged** 729571d (`total_bytes` is the metadata length when above zero, else None and the line stays bytes-only; copy per the #304 table) |
| 306 | `[P2/design] Ratify the extraction notice's "Hide until Serat closes" action; strip panel placement rule (36 px = 30 px strip + 6 px gap)` | frontend-designer | 261, 264 | **merged** 7a05992 (with #261) |
| 307 | `[P2/impl] serat-extract-docx worker (D6 order 3): paragraph, heading and table blocks under sec:n, document metadata, zip 9.10.1, hostile tests` | rust-core-dev | 292, 311 | **merged** c7307f8 (zip 9.10.1 after the BLOCKING zip 8.6 advisories) |
| 308 | `[P2/impl] Query block: sq fences inside callouts; #^block link targets scroll to the block` (left out of #291) | vue-frontend-dev | 291 | **merged** 1fd2640 |
| 309 | `[P2/impl] Query block widget breaches NFR-PRF-02 on the #290 harness: chunk the draw across frames or virtualise rows` | vue-frontend-dev | 290, 291 | **merged** b644751 (chunked draw after the first 50 cells; cached-100 draw 97–99% on time, fresh-500 first paint p95 27 ms; the mid-draw key stays short because a miss relayouts the whole table → #319) |
| 310 | `[P2/test] cargo-deny fails on main with five advisories (rustix, chrono, serde_json): bump or document each` | test-engineer | — | **merged** 0989dfa (re-authored -r; chrono ignored until 2027-03-25 pending #313) |
| 311 | `[P2/design] ADR-0024 Amendment 4: DOCX sec:n locator, headings in tables/text boxes start no section, level clamp and style-id match, part caps, duplicate zip entry names last-wins` | architect | 307 | **merged** 3df6377 |
| 312 | `[P2/design] Online-only spec rulings from #303: a binary with no viewer downloads in place; note embeds probe with asset_info until transclusion exists` | frontend-designer | 303, 304 | **merged** 9c369b7 |
| 313 | `[P2/impl] Replace chrono (RUSTSEC-2026-0543, unmaintained) with jiff or time in serat-app; drop the deny ignore` | tauri-app-dev | 310 | **merged** f896a1a (re-authored -r; jiff; Windows zone fallback logged) |
| 314 | `[P2/impl] serat-extract-xlsx worker (D6 order 4): row-window blocks per sheet under Sheet!A1:D50, shared strings, dates by number format, ceilings, hostile tests` | rust-core-dev | 307, 311, 316 | **merged** 376cc0c (re-authored -r squash; two review rounds: numFmt read inside `<dxfs>`, uncharged shared strings; bench 50k cells cold p95 103–171 ms, warm 37–48 ms) |
| 315 | `[P2/lead] Status refresh 6 and task list at 0989dfa` | lead | — | **merged** 6f631f4 |
| 316 | `[P2/design] ADR-0024 Amendment 5: XLSX ceilings bind, 256 MiB all-sheets budget, time-only formats as HH:MM:SS text under a day, built-in date ids 27–36 and 50–58 stay numbers` | architect | 314 | **merged** a5e030e (re-authored -r) |
| 317 | `[P2/test] serat-extract supervisor tests do not race a 400 ms wall clock` | test-engineer | 314 | **merged** b6b3133 (3 s deadlines for timeout modes; behavioural asserts; bounded polling) |
| 318 | `[P2/impl] Extraction clean-up at close is judged once the worker threads have stopped, not raced` (one-off gate failure on #316) | tauri-app-dev | 260, 294 | **merged** 02d3518 (a worker's claim outlived its committed result; `shutdown_for_close` joins with a 5 s bound, pending work defers to a later open) |
| 319 | `[P2/impl] Query block: virtualise rows beyond the first screen, then a quiet or hosted #290 sitting decides NFR-PRF-02` | vue-frontend-dev | 309 | **merged** 45fc764 (re-authored -r squash; 24-line window, no-wrap cells per #326; on time at load 2–4: cached-100 99.8/99.8%, typing 98.6/97.4%, mid-draw 90/92%; NFR-PRF-02 waits on a quiet or hosted sitting) |
| 320 | `[P2/impl] serat-extract PPTX worker (D6 order 5): one block per slide under s:n, notes, tables, grouped shapes, ceilings, hostile tests, bench` | rust-core-dev | 314, 321 | **merged** ad8e841 (re-authored -r squash; sections no longer double count) |
| 321 | `[P2/design] ADR-0024 Amendment 6: PPTX rulings (hidden slides read and numbered, title plus body blocks, notes appended, groups under the 256 depth, unread parts, placeholders dropped, ceilings bind)` | architect | 320 | **merged** a4fa912 (re-authored -r) |
| 322 | `[P2/lead] Status refresh 7 and task list at a4fa912` | lead | — | **merged** f37e32f |
| 323 | `[P2/impl] serat-extract EPUB worker (D6 order 6): spine items under sec:n, XHTML text with an own 2,125-name entity table, OPF metadata, damaged items stop alone, ceilings, hostile tests, bench` | rust-core-dev | 320, 325 | **merged** cd83127 (re-authored -r squash; three review rounds: quick-xml's entity table wrong for 444 names, eager href resolution) |
| 324 | `[P2/impl] serat-extract EML worker (D6 order 7): headers to metadata, plain-or-HTML body, parts under sec:n, one attached-message level, attachment blocks, ceilings, hostile tests, bench` | rust-core-dev | 323, 327 | **merged** e2bafa6 (re-authored -r squash; three review rounds: blankness on encoded bytes, attached messages charged to the body budget, a quadratic unclosed-tag fallback) |
| 325 | `[P2/design] ADR-0024 Amendment 7: EPUB rulings (sec:n as spine position, non-linear items read, damaged item stops alone, nav document read, no new metadata fields, ceilings bind)` | architect | 323 | **merged** 8db1ba7 (re-authored -r) |
| 326 | `[P2/design] Query block spec: windowed-table rulings (no-wrap cells cut at 32em with ellipsis, 24-line box with a count line, find and browse mode see drawn rows)` | frontend-designer | 319 | **merged** bf90ca2 |
| 327 | `[P2/design] ADR-0024 Amendment 8: EML rulings (part numbering, attachment block per named part, metadata headers, S/MIME, blank judged after decoding, charsets, ceilings)` | architect | 324 | **merged** b4dc12e (Status conflict with #323 resolved by the lead) |
| 328 | `[P2/lead] Status refresh 8 and task list at e2bafa6` | lead | — | **merged** b99ff11 |
| 329 | `[P2/test] blockWidgets and queryCallout tests wait for CodeMirror's bounded parse through a shared test helper` (found by #300's slow-clock sweep) | test-engineer | 300 | **merged** ef54518 |
| 330 | `[P2/req] PRD v1.21: NFR-PRF-05 post-#301 estimate condition replaces the interim "until #301 lands" wording; the 1,400–3,500-note miss recorded as measured` | product-analyst | 301 | **merged** f04753d |
| 331 | `[P2/design] ADR-0022 Amendment 3: option 3 (grouped pass for early rollups, one statement) into P2; hub sources priced by real links; interim lines lapse; v1.20 replaces Amendment 1 decision 1(a)` | architect | 301, 330 | **merged** a913c05 |
| 332 | `[P2/impl] serat-sq grouped lowering for early rollups (Amendment 3 brief 1): one grouped pass, differential test; the two range-sum-rollup rows asserted only after hosted figures on the branch` | rust-core-dev | 331, 343 | held at 69fd4ba: 118.5–131.6 ms p95 on hosted Windows (run 52781415522); continues with Amendment 4 decisions 2 and 5 after #343 |
| 333 | `[P2/impl] serat-index estimate(): price early rollups over hub sources by the source's real link count instead of the mean pivot multiplier` (Amendment 3 brief 2) | rust-core-dev | 332 | pending |
| 334 | `[P2/req] PRD: pricing early rollups by real links moves some hub-heavy queries over the warn tier into the estimate-and-warn class` (Amendment 3 consequence) | product-analyst | 333 | pending |
| 335 | `[P2/test] budgets.yml: assert the near-tier (180–200k estimate) sum-rollup row once #333 lands` (Amendment 3: bound, a miss blocks GO) | test-engineer | 333 | pending |
| 336 | `[P2/lead] Status refresh 9 and task list at a913c05` | lead | — | **merged** 5579b0b |
| 337 | `[P2/impl] Windows builds and tests again: WORKER_NICE dead code off Linux, and the failures it hid` (NFR-MNT-01, FR-BIN-07; ADR-0024) | rust-core-dev | — | **merged** 9d5643f |
| 338 | `[P2/impl] open-tasks-sort-by-note-field over 100 ms on hosted Windows: join the note's early fields once per note` (NFR-PRF-05) | rust-core-dev | — | **merged** bd49bb9 |
| 339 | `[P2/design] ADR-0022 Amendment 4: wider fields index and id-ordered visit for the grouped pass` (NFR-PRF-05) | architect | 332 | **merged** 1b84779 |
| 340 | `[P2/impl] zbus 5.19.2 and zvariant 5.15.2: RUSTSEC-2026-0724, 0740, 0741` (NFR-SEC-07) | rust-core-dev | — | **merged** 9d5643f |
| 341 | `[P2/lead] Combined branch of #337, #340 and #342 for one hosted ci run` | lead | 337, 340, 342 | **merged** 9d5643f |
| 342 | `[P2/test] watcher coalescing tests independent of the clock` (FR-VLT-04, NFR-MNT-01; ADR-0015) | test-engineer | — | **merged** 9d5643f |
| 343 | `[P2/impl] Widen ix_fields_note_key to (note_id, key, on_task, val_text), INDEX_VERSION 19` (Amendment 4; NFR-PRF-05, NFR-PRF-03, NFR-PRF-04) | rust-core-dev | 339 | **merged** ccf5102 with `ix_links_tag` (Amendment 5); save condition missed and waived by the owner, 2026-12-31 |
| 344 | `[P2/impl] tag query at 100.5 ms p95 on hosted Windows` (NFR-PRF-05; run 52800681610) | rust-core-dev | 338 | closed: superseded by Amendment 5, built in #343 (branch not merged) |
| 345 | `[P2/lead] Status refresh 10 and task list at 1b84779, with the hosted-runs correction` | lead | — | **merged** |
| 346 | `[P2/design] ADR-0022 Amendment 5: an index of each note's tags` (NFR-PRF-05) | architect | 344 | **merged** |
| 347 | `[P2/test] Benchmark inline tags and unresolved links` (NFR-PRF-05, FR-STR-06) | test-engineer | 343 | **merged** ccf5102 |
| 348 | `[P2/design] Tag cases missing from grammar/conformance.md` (FR-STR-06) | architect | — | **merged** |
| 349 | `[P2/impl] Tags joined by "or" looked up together` (NFR-PRF-05; Amendment 6) | rust-core-dev | 343 | approved; merge after two hosted Windows runs of the merge head |
| 350 | `[P2/req] Whether a task has tags of its own in SQ` (FR-LNS-05) | product-analyst | — | **merged** |
| 353 | `[P2/impl] Tag index follow-ups from review` (NFR-PRF-03, NFR-PRF-05) | rust-core-dev | 343 | approved, checked, next to merge (branch `task/p2-361-tag-followups-combined`) |
| 354 | `[P2/test] Case folding of tags in lowering_diff` (FR-STR-06) | test-engineer | 343 | as #353 |
| 355 | `[P2/test] The startup scale check prints its evidence on a FAIL` (NFR-PRF-01) | test-engineer | — | as #353 |
| 357 | `[P2/req] Whether the cost estimate follows the plan for tag queries` (NFR-PRF-05) | product-analyst | 349 | pending |
| 358 | `[P2/impl] Measure #338's task sort on done tasks` (NFR-PRF-05) | rust-core-dev | 338 | measured, no fix needed; closes with #349's Amendment 6 |
| 359 | `[P2/test] The checkpoint test no longer assumes an idle writer` (NFR-MNT-01; ADR-0014) | test-engineer | — | as #353 |
| 360 | `[P2/impl] Open tasks filtered by the note's tag` (NFR-PRF-05) | rust-core-dev | 349 | parked: misses its limit; the owner decides after #349 |
| 362 | `[P2/lead] Record the owner's decisions of 2026-12-31` (FR-STR-12, FR-LNS-05, FR-LNS-06) | lead | — | this change |
| 363 | `[P2/design+impl] Search returns extracted text with its locator` (FR-NAV-08, FR-BIN-06; ADR-0024) | architect, rust-core-dev, tauri-app-dev | — | in progress |
| 364 | `[P2/impl] Opening a hit opens the viewer at its locator` (FR-BIN-06, FR-NAV-08; ADR-0017) | vue-frontend-dev | 363 | pending |
| 365 | `[P2/design] Field assistance and table cell-edit specs` (FR-EDT-05, FR-VIW-05, FR-VIW-07, FR-VIW-08, FR-EDT-08; ADR-0008, ADR-0021) | frontend-designer | — | in progress |
| 366 | `[P2/impl] Field highlighting and field-name completion` (FR-EDT-05, NFR-PRF-02) | vue-frontend-dev, tauri-app-dev | 365 | pending |
| 367 | `[P2/test] The owner's Dataview export tool, copies without names or paths` (FR-STR-06, US-11) | test-engineer | 362 | in progress |
| 368 | `[P2/test] Conformance cases for criteria new to P2` (FR-STR-12, FR-LNS-05, FR-LNS-06, FR-BIN-04) | test-engineer | 362 | pending |
| 369 | `[P2/impl] Theming study tasks 7, 8 and 9` (NFR-USE-03, NFR-USE-02) | vue-frontend-dev, test-engineer, frontend-designer | — | pending |

B.2 (#267, #276, #280), B.3 (#278), B.4 (#285), B.5 (#288, #291) and A.4 (#266) are merged; the query-block spec (#289) is merged; the widget's draw breached NFR-PRF-02 on the #290 harness; the chunked draw (#309) and the windowed rows (#319, with the #326 rulings) are merged and the scenarios pass on a quiet machine and on hosted runners, so NFR-PRF-02 waits only on its RM-1 run; B.6 waits on the D2 export (#237); C.2 onward waits for the P1 week (D1); D.2 (#256, #257, #287), the queue (#260), its app wiring (#294), the strip's extraction state (#261) and the CSV worker (#292) are merged, the DOCX, XLSX, PPTX, EPUB and EML workers (#307, #314, #320, #323, #324) are merged under ADR-0024 Amendments 4–8 (#311, #316, #321, #325, #327), so all seven D6 formats are in; F.2 briefs A, B and C (#268, #274, #275, #296) are merged with the online-only spec (#304, #312), the embed marker (#303), the flag retirement (#299) and the size line (#305) merged; F.4 (#242) is merged with 22 gated rows; cargo-deny is clean on main (#310, #313); the two timing races found by the gates are fixed (#317, #318).
