---
project: Serat
artifact: P2 task list
phase: 01-planning
owner: lead
---

# P2 — Structure: types, SQ, writable tables — Task List

**Gate (charter §Milestones):** every Dataview query (DQL) in the owner's vault expressible in SQ; a cell edit survives the hostile tests (concurrent edit, undo/redo, crash mid-write); a phrase inside a PDF findable from the note search box. Protocol: `docs/05-testing/p2-gate-protocol.md` (task #238, not yet written). Plan: `docs/01-planning/plan-p2-structure.md` (#231).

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
| 251 | `[P2/impl] One links row per occurrence inside nested list items` (pre-existing, seen in the #240 review) | rust-core-dev | 240 | in progress |
| 252 | `[P2/design] ADR-0021 .fff and quoted-checkbox text; §4.6 version 14 status; #240 implementation readings` | architect | 240 | in review (branch task/p2-252-255-design with #255) |
| 253 | `[P2/impl] Persisted [ui] theme setting, window theme at launch, get/set ui theme IPC` (theming task 4) | tauri-app-dev | 249 | **merged** f72e522 (re-authored -r; Linux System re-reads the portal; in-app notice for bad values is #263) |
| 254 | `[P2/impl] Theme mode switch: store, palette command theme.cycle, status-strip control` (theming task 5) | vue-frontend-dev | 253, 264 | **merged** f1ddcac |
| 255 | `[P2/design] ADR-0024 Amendment 1: extractor input as bytes on stdin, FailureKind::SandboxViolation` (from #244) | architect | 244 | in review (with #252) |
| 256 | `[P2/impl] serat-extract supervisor and extraction cache on the sandboxed child` (D.2) | rust-core-dev | 255 | pending |
| 257 | `[P2/impl] PDF worker, then one task per format in the D6 order` (D.3) | rust-core-dev | 256 | pending |
| 258 | `[P2/impl] Windows confinement: AppContainer plus job object` | rust-core-dev | 256 | pending (needs a Windows CI run) |
| 259 | `[P2/impl] macOS confinement including a memory limit` | rust-core-dev | 256 | pending (needs a macOS run) |
| 260 | `[P2/impl] Extraction queue in serat-index (ADR-0024 decision 4)` (D.4) | rust-core-dev | 256, 240 | pending |
| 261 | `[P2/impl] Index status shows extraction off and why` (FR-BIN-10) | tauri-app-dev, vue-frontend-dev | 256 | pending |
| 262 | `[P5/release] Ship and sign the extraction worker binaries` | release-engineer | 257 | pending (P5) |
| 263 | `[P2/impl] Settings-file problems reach the user in-app (strip notice), not only stderr` (from the #253 review) | tauri-app-dev, vue-frontend-dev | 253 | pending |
| 264 | `[P2/design] Status-strip theme control spec and components.md row` (theming task 5 gap) | frontend-designer | — | **merged** e4d7292 |
| 265 | `[P2/design+impl] Pre-paint theme: an enum-chosen init script sets data-theme before the first frame` (study §2.3 layer 3; from the #254 review) | tauri-app-dev, architect | 253, Linux probe (study task 8) | pending |
| 266 | `[P2/test] TC-031 over the benchmark vault, registry reload within one second, coercion table` (A.4) | test-engineer | 240 | in progress |
| 267 | `[P2/impl] New crate serat-sq: lexer, parser, typechecker, codegen to exactly one statement with a plan` (B.2) | rust-core-dev | 233, 240 | in progress |
| 268 | `[P2/impl] FR-VLT-12 brief A: VaultError::NotLocal, path-only rows, indexing never hydrates` (ADR-0018; #241 part 2) | rust-core-dev | 270 | blocked: schema 14 has no `local` column |
| 269 | `[P2/lead] Status refresh 3 and task list at 22e5f25` | lead | — | this change |
| 270 | `[P2/design] ADR-0018 item 6 DDL (`local` with CHECKs on notes), INDEX_VERSION 15` | architect | 252 | in progress (stacked on #252) |

B.2 (#267) and A.4 (#266) are open; B.3 waits on the D2 export (#237); B.4/B.5 open when #267 merges; C.2 onward waits for the P1 week (D1); D.2 onward (#256–#261) opens when #255 merges.
