---
project: Serat
artifact: P2 status
phase: 01-planning
owner: lead
status: in progress — 2026-12-25 (refresh 1, main aefca55, #243) — M1 design ready not reached; five tasks in progress (#230, #232–#235)
---

# P2 — Structure: types, SQ, writable tables — Status

**Gate (charter §Milestones):** every Dataview query (DQL) in the owner's vault expressible in SQ; a cell edit survives the hostile tests; a phrase inside a PDF findable from the note search box. Protocol: `docs/05-testing/p2-gate-protocol.md` (#238, not yet written). Plan and milestones M1–M5: `docs/01-planning/plan-p2-structure.md`.

**Where P2 stands.** Started 2026-12-25 on the owner's "go" with the P1 gate not yet run (P1 status: `status-p1-editor.md`, refresh 17). The plan (#231) is merged; the four M1 design tasks (#232 type notes, #233 SQ grammar, #234 patch contract, #235 extractor contract) and theming task 2 (#230) are in progress on their branches. Nothing of P2 is on `main` yet except the plan and this kickoff.

`main` == integration branch `claude/great-mccarthy-jywddn` == **aefca55**. Every merge goes through the P1 gate script first (fmt, clippy `--all-targets -D warnings`, `cargo test --workspace`, the five doclint bins, the generated-TypeScript drift check, `vue-tsc`, `vitest`, the webview bundle rebuild) and pushes to both branches. The P1 gate's `cargo check -p serat-app --release` step is not in the rebuilt script (lost with the 2026-12-24 container); it returns in the first P2 gate run that touches serat-app.

## Owner decisions recorded during P2

1. D1: start P2 design, theming and #230 before the P1 week; workstream C implementation waits for the week (2026-12-25).
2. D2: the owner exports every Dataview query into `bench/compat/dataview/` before M1 closes (owed).
3. D3: `dataviewjs` is outside the gate by C-03; the charter gate reads "Dataview query (DQL)".
4. D4: theming study questions 1–10 answered as the study recommends (plan §8).
5. D5: #219 Linux cold start in the second half of P2, after M2.
6. D6: extractor order PDF, then CSV, DOCX, XLSX, PPTX, EPUB, EML (the lead's full ordering, accepted by the owner; the plan recommended only the first two).
7. D7: FR-VLT-12 early, right after M1, with ADR-0018's review and acceptance first.

## Milestones

| Milestone | State |
|---|---|
| M1 design ready | in progress: #232–#235 on branches; #236 waits on #232 |
| M2 SQ reads | not started |
| M3 cells write | not started (waits for the P1 week, D1) |
| M4 binaries | not started |
| M5 gate | not started; D2 export owed |

## Owner-side items carried from P1

The week in the vault, the RM-1 scanner-on runs and the C-06 reading on NFR-PRF-01 (`status-p1-editor.md`). Deleting merged `task/*` branches on origin stays the owner's.

## Merged in P2

| # | Merge | What |
|---|---|---|
| 231 | aefca55 | P2 plan |
