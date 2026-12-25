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
| 238 | `[P2/test] P2 gate protocol` (§6) | test-engineer | 233, 234 | approved, in the gate (task/p2-238-gate-protocol-r) |
| 239 | `[P2/design] Dark token set and theme-matrix contrast table` (theming task 1) | frontend-designer | — | **merged** 318b8c5 |
| 240 | `[P2/impl] Type registry, inline-field indexing with the fence exclusion, typed coercion, schema additions, INDEX_VERSION 14` (A.3) | rust-core-dev | 232, 236, 245 | in progress: PR A `task/p2-240a-inline-fields` (parser fixes, positions, literals, schema 14); PR B type notes and registry next; A and B land together under INDEX_VERSION 14 |
| 241 | `[P2/design+impl] Review and accept ADR-0018, then FR-VLT-12 online-only files` (F.2) | architect, then rust-core-dev, tauri-app-dev and vue-frontend-dev (each records its ADR-0018 objections first) | D7: after M1 | part 1 **merged** 0e00f92 (ADR-0018 accepted pending role objections; briefs A/B/C); part 2 after M1 |
| 242 | `[P2/test] NFR-PRF-05 and NFR-PRF-09 budget jobs (ADR-0019)` (F.4) | test-engineer | 233, 235, 240 | pending (needs the SQ executor from #240/B.2 for a query to time) |
| 243 | `[P2/lead] P2 kickoff docs: decisions D1–D7 recorded, this list, the status file, charter gate wording` | lead | 231 | **merged** 67ec666 |
| 244 | `[P2/impl] Extractor sandbox spike: Linux syscall filter and memory cap, Windows job object, macOS sandbox for the extraction child` (NFR-SEC-03; from ADR-0024) | rust-core-dev | 235 | pending |
| 245 | `[P2/design] ADR-0021 Amendment 1 (task-line fields, bracketed grammar, inferred dates, quoted scalars, stale mark), ADR-0008 A1 narrowed for views, ADR-0022 touch` (from the #240 implementability review and PRD v1.16) | architect | 233, 236 | **merged** 7a53c3b |
| 246 | `[P2/req] PRD v1.17: HTML-block and link exclusions, quoted scalars, fields.on_task, Dataview claims corrected, cell-edit write path blocked on two-pane undo` | product-analyst | 245 | approved, queued for the gate (task/p2-246-prd-v1-17) |
| 247 | `[P2/test] vitest job in ci.yml on ubuntu and Windows (gate.needs): TC-033 front-end undo cases, theme-matrix tests, the app unit suite` (prerequisite named by #238) | test-engineer | 238 | pending |
| 248 | `[P2/lead] Status refresh 2 and task list at 7a53c3b; plan F.4 corrected` | lead | — | this change |

Tasks for B.2 onward, C.2 onward and D.2 onward open when their design task merges (plan §9).
