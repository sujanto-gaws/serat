---
project: Serat
artifact: P2 task list
phase: 01-planning
owner: lead
---

# P2 — Structure: types, SQ, writable tables — Task List

**Gate (charter §Milestones):** every Dataview query (DQL) in the owner's vault expressible in SQ; a cell edit survives the hostile tests (concurrent edit, undo/redo, crash mid-write); a phrase inside a PDF findable from the note search box. Protocol: `docs/05-testing/p2-gate-protocol.md` (task #238, merged 7cf7d77). Plan: `docs/01-planning/plan-p2-structure.md` (#231).

**Entry decision (owner, 2026-12-25, D1):** P2 design work, theming tasks and #230 start with the P1 gate not yet run; implementation that changes the editor or the write path (workstream C) waits for the owner's week in the vault. Same precedent as P0→P1.

**Decisions in force (owner, 2026-12-25):** D1–D7 as the plan §8 records them; the Dataview export (D2) is owed by the owner before M1 closes.

**Requirements in scope (43):** FR-VLT-06/12 · FR-EDT-04/05/06/08/09 · FR-NAV-03/05/08 · FR-STR-01/02/04/05/06/07/08/09/10 · FR-VIW-01/05/06/07/08 · FR-BIN-04/05/06/07/08/09/10/13/14/19 · FR-LNS-08/09 · FR-PLT-05 · NFR-PRF-05/09 · NFR-SEC-03 · NFR-REL-03 · NFR-USE-03 · NFR-MNT-03.
**Stories:** US-02, US-03, US-05, US-09..14, US-18..23, US-26, US-29, US-38, US-43. **ADRs:** 0001, 0002, 0003, 0004, 0005, 0008, 0010, 0016, 0017, 0018, 0019, 0020 (+ new ones from #232, #234, #235). Each row's FR/NFR IDs are on the shared task list and in the plan §4; the design tasks' IDs: #232 FR-STR-01/02/04/05, #233 FR-STR-06..10 and NFR-PRF-05, #234 FR-VIW-05..08, FR-EDT-08, FR-VLT-06, NFR-MNT-03, #235 FR-BIN-04..10/19, FR-NAV-08, NFR-SEC-03, NFR-REL-03, NFR-PRF-09, #230 NFR-USE-02/03.

**Working rules:** as P1 (`tasks-p1-editor.md`): one worktree per teammate; branch `task/p2-<nn>-<slug>` from `main`; lead merges only after code-reviewer approval and the full local gate; every gated merge pushes to `main` and `claude/great-mccarthy-jywddn`; nobody commits another teammate's work; numbers continue the permanent scheme (#230 and #231 predate this list).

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
| 242 | `[P2/test] NFR-PRF-05 and NFR-PRF-09 budget jobs (ADR-0019)` (F.4) | test-engineer | 233, 235, 240 | pending (needs the SQ executor from #240/B.2 for a query to time) |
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
| 257 | `[P2/impl] PDF worker, then one task per format in the D6 order` (D.3) | rust-core-dev | 256 | at the gate (task/p2-257-pdf-worker-r: `lopdf` 0.48 MIT, 55 transitive crates; contract gaps → #284) |
| 258 | `[P2/impl] Windows confinement: AppContainer plus job object` | rust-core-dev | 256 | pending (needs a Windows CI run) |
| 259 | `[P2/impl] macOS confinement including a memory limit` | rust-core-dev | 256 | pending (needs a macOS run) |
| 260 | `[P2/impl] Extraction queue in serat-index (ADR-0024 decision 4)` (D.4) | rust-core-dev | 256, 240 | pending |
| 261 | `[P2/impl] Index status shows extraction off and why` (FR-BIN-10) | tauri-app-dev, vue-frontend-dev | 256 | pending |
| 262 | `[P5/release] Ship and sign the extraction worker binaries` | release-engineer | 257 | pending (P5) |
| 263 | `[P2/impl] Settings-file problems reach the user in-app (strip notice), not only stderr` (from the #253 review) | tauri-app-dev, vue-frontend-dev | 253 | pending |
| 264 | `[P2/design] Status-strip theme control spec and components.md row` (theming task 5 gap) | frontend-designer | — | **merged** e4d7292 |
| 265 | `[P2/design+impl] Pre-paint theme: an enum-chosen init script sets data-theme before the first frame` (study §2.3 layer 3; from the #254 review) | tauri-app-dev, architect | 253, Linux probe (study task 8) | pending |
| 266 | `[P2/test] TC-031 over the benchmark vault, registry reload within one second, coercion table` (A.4) | test-engineer | 240 | **merged** 1bc9525 |
| 267 | `[P2/impl] New crate serat-sq: lexer, parser, typechecker, codegen to exactly one statement with a plan` (B.2) | rust-core-dev | 233, 240 | **merged** 6263101 (re-authored -r; 62 run / 32 refused conformance cases) |
| 268 | `[P2/impl] FR-VLT-12 brief A: VaultError::NotLocal, path-only rows, indexing never hydrates` (ADR-0018; #241 part 2) | rust-core-dev | 270 | **merged** c44a127 (Windows case cfg-gated, unrun) |
| 269 | `[P2/lead] Status refresh 3 and task list at 22e5f25` | lead | — | **merged** c4bffea |
| 270 | `[P2/design] ADR-0018 item 6 DDL (`local` with CHECKs on notes), INDEX_VERSION 15` | architect | 252 | **merged** e67dc7d (INDEX_VERSION 16) |
| 271 | `[P2/req] PRD v1.18: extractor input cap under FR-BIN-05, allow-list digest rule under NFR-SEC-03` | product-analyst | 255 | **merged** 45f90c5 |
| 272 | `[P2/test] FR-STR-05 range-scan bench: a typed range over 10,000 notes is an indexed scan under 100 ms (budgets.yml)` | test-engineer | 267 | approved; at the gate (re-authored task/p2-272-range-scan-bench-r; asserts on ubuntu and Windows; first hosted run owed) |
| 273 | `[P2/design] SQ grammar gaps from the #267 implementation; ADR-0022 update; ADR-0021 Amendment 2 (tasks.due holds a Date or nothing)` | architect | 267 | **merged** fdc5ad8 (re-authored -r) |
| 274 | `[P2/impl] FR-VLT-12 brief B: IpcError::NotLocal, hydrate on explicit open, local fields, IndexStatus.not_local, asset-scheme and .gitignore leaks closed` (ADR-0018 :317) | tauri-app-dev | 268 | in review (25a6e6f; first push covered only the two leaks and was sent back for the rest of brief B) |
| 275 | `[P2/impl] FR-VLT-12 brief C: webview shows not-local files and offers the download (hydrate)` | vue-frontend-dev | 274 | pending |
| 276 | `[P2/impl] SQ executor: statement types in serat-core, execution in serat-index on read connections, serat-app composes; link binding, unresolved-link report, cost estimate, expensive refusal, staleness check` (B.2 second half) | rust-core-dev | 267 | **merged** 7c05ae6 (warn above 200k estimated lookups, refuse above 5M) |
| 277 | `[P2/impl] tasks.due accepts only Date values; INDEX_VERSION 17` (ADR-0021 Amendment 2) | rust-core-dev | 273 | **merged** 9ed113b |
| 278 | `[P2/test] SQ conformance runner over grammar/conformance.md, one-statement pin, depth-cap pair, CI job` (B.3 without the D2 corpus) | test-engineer | 267 | **merged** 97c8f3b (71 run, 37 refused, 4 warning, 9 provenance, 18 limit pairs; gates on ubuntu and Windows) |
| 279 | `[P2/req] PRD v1.19: SQ cost tiers, unresolved-link rule, the shapes NFR-PRF-05 binds` | product-analyst | 276, 281 | in review (task/p2-279-prd-v1.19; two wording SHOULDs being applied) |
| 280 | `[P2/impl] serat-sq lowering: page by note id before pivoting when no filter, sort or group reads pivoted fields` (TC-036 untyped all-notes shape 79/128 ms) | rust-core-dev | 276 | in progress (one branch with #282, #283) |
| 281 | `[P2/req+design] NFR-PRF-05 binds every shape except a full scan with a rollup before the limit above the warn tier; estimate-and-warn final for P2` (ADR-0022 Amendment 1) | architect | 276 | **merged** ff63299 |
| 282 | `[P2/impl] estimate() prices RollupPlan::tasks` | rust-core-dev | 276 | in progress (with #280) |
| 283 | `[P2/impl] Unused grouped lets are dropped so an unused early rollup cannot exempt a query` | rust-core-dev | 281 | in progress (with #280) |
| 284 | `[P2/design] contracts/extractor.rs: metadata fields, block offsets, the Encrypted kind's caching rule` (from the #257 review) | architect | 257 | pending |
| 285 | `[P2/impl] query Tauri command: QueryService per vault, off-thread run, QueryAnswer with anchors, cost and link warnings` (B.4) | tauri-app-dev | 276 | in progress |
| 286 | `[P2/lead] Status refresh 4 and task list at ff63299` | lead | — | this change |

B.2 (#267, #276, #280), B.3 (#278), B.4 (#285) and A.4 (#266) are merged or at the gate; B.5 (#288) and the query-block spec (#289) are in review; B.6 waits on the D2 export (#237); C.2 onward waits for the P1 week (D1); D.2 (#256, #257) is merged, #260 and #284/#287 are in review, the CSV worker (#292) follows the D6 order; F.2 brief B (#274) is at its review fixes, brief C (#275) next.
