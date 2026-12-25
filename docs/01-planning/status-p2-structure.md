---
project: Serat
artifact: P2 status
phase: 01-planning
owner: lead
status: in progress — 2026-12-25 (refresh 5, main 186957b, #302) — M1 reached (D2 export owed); M2 nearly complete (query command #285, paging #280 and the CSV worker at the gate; block widget #288 approved; NFR-PRF-05 rollup-sort breach ruled by #297/#298); FR-VLT-12 brief B merged, brief C IPC at the gate and UI in review; M4: PDF worker, metadata, extraction queue and its app wiring merged or at the gate
---

# P2 — Structure: types, SQ, writable tables — Status

**Gate (charter §Milestones):** every Dataview query (DQL) in the owner's vault expressible in SQ; a cell edit survives the hostile tests; a phrase inside a PDF findable from the note search box. Protocol: `docs/05-testing/p2-gate-protocol.md` (#238, not yet written). Plan and milestones M1–M5: `docs/01-planning/plan-p2-structure.md`.

**Where P2 stands.** Started 2026-12-25 on the owner's "go" with the P1 gate not yet run (P1 status: `status-p1-editor.md`, refresh 17). Fifty-one P2 merges so far. The M1 design set, the type registry and inline fields (#240; INDEX_VERSION 14 → 17 through #251, #270, #277; 18 reserved by #297 PR 1), theming tasks 1–6, the gate protocol (#238) and the vitest job (#247) are merged. M2: the `serat-sq` compiler (#267), the executor with cost tiers (#276), the conformance runner (#278), the rulings (#273, #281), PRD v1.19 (#279) and the query-block spec (#289) are merged; the `query` command (#285) and the paging lowering with the estimate fixes (#280, #282, #283) are at the gate; the fenced `sq` block widget (#288) is approved and waits for #285. The NFR-PRF-05 rollup-sort breach found by #242 is ruled: ADR-0022 Amendment 2 (#297: the gate exception is per row; the links-index lever, PR 1 at the gate, PR 2 after #280) and PRD v1.20 (#298: value, filtered and task rollup sorts are estimate-and-warn, with #301 as the precondition for an estimate-based exemption). F.4 (#242) holds for the first hosted budgets run. FR-VLT-12 (D7): brief A (#268) and brief B (#274, with the serat-app rule that no raw file read bypasses serat-vault) merged; ADR-0018 is amended (#275: one explicit per-file `hydrate` with progress and cancel); brief C's IPC half (#275) is at the gate and its UI half (#296) is in review. M4: the PDF worker (#257), document metadata (#284, #287), ADR-0024 Amendment 3 (#295) and the extraction queue (#260) are merged; the app wiring (#294) and the CSV worker (#292) are at the gate; the strip's extraction state (#261) is in progress. Settings problems reach the strip (#263, at the gate). The owner's "go" items are listed under owner-side items.

`main` == integration branch `claude/great-mccarthy-jywddn` == **186957b**. Every merge goes through the P1 gate script first (fmt, clippy `--all-targets -D warnings`, `cargo test --workspace`, the five doclint bins, the generated-TypeScript drift check, `vue-tsc`, `vitest`, the webview bundle rebuild) and pushes to both branches. The gate runs as a serialised chain since the 2026-12-25 container restart; a branch is pushed only after its own VERIFIED line, and a failed gate is re-run only after the cause is read (two this refresh: a vitest flake under load, #300, and a new clippy rule from #274 hitting #263's `.bad` copy).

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
| M1 design ready | **reached** 22e5f25: ADR-0021 (+Amendment 1), ADR-0022, ADR-0008 Amendment 1, ADR-0024 merged, PRD v1.16 and v1.17 merged, A.3 (#240) merged; the D2 export (owner) is the one open item |
| M2 SQ reads | nearly complete: #266, #267, #276, #278, #273, #277, #281, #279, #289 merged; #285 (`query` command), #280/#282/#283 at the gate; B.5 block widget (#288) approved, waits for #285; the rollup-sort breach ruled (#297 Amendment 2, #298 PRD v1.20), PR 1 at the gate, PR 2 and #301 next; F.4 (#242) holds for the first hosted run |
| M3 cells write | not started (waits for the P1 week, D1) |
| M4 binaries | PDF path complete to the index: #244, #255, #256, #257, #284, #287, #295, #260 merged; #294 (app wiring) and #292 (CSV worker) at the gate; #261 (strip state) in progress; #258/#259 (Windows, macOS confinement) and #262 (shipping the workers) open |
| M5 gate | protocol #238 merged, §2.4 per-row exception (#297); D2 export owed; owner questions in the protocol block GO; the first hosted budgets run for #242 is owed before its rows count |

## Owner-side items carried from P1

The week in the vault, the RM-1 scanner-on runs and the C-06 reading on NFR-PRF-01 (`status-p1-editor.md`). Deleting merged `task/*` branches on origin stays the owner's. New in P2: the D2 Dataview export into `bench/compat/dataview/` (blocks #237 and the gate population); a ruling on FR-STR-12, FR-LNS-06 and the read part of FR-LNS-05 moving into P2 Must for the gate's TASK clause (raised by #236); the two protocol questions from #238 (do inline DQL queries count; do non-trust Obsidian reaches fail P2). New since refresh 2: the Linux theme probe (theming study task 8: the GTK behaviour #253 and #254 handle from source only) and the #265 pre-paint decision; the ADR-0018 role objections (none raised by rust-core-dev in #268 or tauri-app-dev in #274). New since refresh 3: the first hosted runs of the new asserting jobs (#272 `prf05-range-scan`, #278 conformance on Windows) are owed before they count as gate evidence (ADR-0019 §2). New since refresh 4: dispatch `budgets.yml` on `task/p2-242-prf05-09-jobs` (the first hosted sitting settles which rollup rows are owed, protocol §2.4); the role objections to ADR-0018 are still owed by vue-frontend-dev and test-engineer; the Windows-only tests of #268/#274 (`windows_vault.rs`) have not run on a Windows runner.

## Merged in P2

| # | Merge | What |
|---|---|---|
| 231 | aefca55 | P2 plan |
| 243 | 67ec666 | kickoff docs, D1–D7, task list, charter DQL wording |
| 232 | c0dc55f | ADR-0021 type notes are ordinary notes, registry is a cache; §4.6 DDL; INDEX_VERSION 14 reserved |
| 230 | 3fb4da6 | overlays, viewers, strip and chrome on token roles; three light AA fixes |
| 234 | f0b9e98 | ADR-0008 Amendment 1 field patch contract; pre-write copy replaces git auto-commit (RISK-001) |
| 235 | 8626075 | contracts/extractor.rs, ADR-0024 worker per format, extraction cache, orchestration in serat-index |
| 239 | 318b8c5 | dark token set, theme matrix (61 text and 42 component pairs AA) |
| 233 | 024dd14 | grammar/sq.ebnf, lowering, conformance suite, ADR-0022 SQ is a closed language |
| 236 | ff9757b | PRD v1.16 P2 rulings; FR-BIN-20 new |
| 241 | 0e00f92 | ADR-0018 accepted pending role objections; FR-VLT-12 briefs (part 1) |
| 245 | 7a53c3b | ADR-0021 Amendment 1; ADR-0008 A1 narrowed for views; conformance 59 cases |
| 238 | 7cf7d77 | P2 gate protocol: DQL population, evidence per clause, GO/NO-GO; vitest CI job named (#247) |
| 246 | 9166b56 | PRD v1.17: exclusions, quoted scalars, fields.on_task, Dataview claims corrected, cell-edit write path blocked on two-pane undo |
| 248 | 16e7038 | status refresh 2; plan F.4 corrected to ADR-0019 eligibility |
| 247 | 14dcf9e | vitest job in ci.yml (ubuntu asserting, Windows report-only) |
| 249 | b4820f7 | dark token blocks installed; color-scheme and accent-color |
| 244 | 5193780 | extractor sandbox spike: Linux seccomp + rlimit child, three-OS table, spawn cost; follow-ups #255–#262 |
| 250 | 18bf684 | no-literal-colour guard and matrix assertion over every theme block |
| 253 | f72e522 | `[ui] theme` setting, window theme at launch, get/set ui theme IPC |
| 264 | e4d7292 | status-strip theme control spec |
| 254 | f1ddcac | theme mode switch: store, `theme.cycle`, strip control |
| 240 | 22e5f25 | inline-field grammar, task-line ownership, type registry, typed coercion, INDEX_VERSION 14 |
| 269 | c4bffea | status refresh 3 |
| 252, 255 | 4d737e7 | ADR-0021 text; ADR-0024 Amendment 1: bytes on stdin, SandboxViolation, 128 MiB TooLarge |
| 251 | b5cf0fd | one links row per occurrence in nested list items, INDEX_VERSION 15 |
| 266 | 1bc9525 | TC-031 over the benchmark vault, registry reload, coercion table |
| 270 | e67dc7d | `notes.local` with CHECKs (ADR-0018 item 6), INDEX_VERSION 16 |
| 271 | 45f90c5 | PRD v1.18: 128 MiB extractor cap, allow-list digest rule |
| 267 | 6263101 | `serat-sq`: lexer to codegen, exactly one statement with a plan |
| 273 | fdc5ad8 | SQ rulings on grammar gaps; ADR-0021 Amendment 2 (`tasks.due` holds a Date or nothing) |
| 268 | c44a127 | FR-VLT-12 brief A: NotLocal, path-only rows, indexing never hydrates |
| 256 | b8438cf | serat-extract supervisor and extraction cache on the sandboxed child |
| 278 | 97c8f3b | SQ conformance runner, one-statement pin, depth-cap pair, CI job |
| 277 | 9ed113b | `tasks.due` Date-only, INDEX_VERSION 17 |
| 276 | 7c05ae6 | SQ executor: link binding, cost tiers (warn 200k, refuse 5M), staleness check |
| 281 | ff63299 | ADR-0022 Amendment 1: NFR-PRF-05 binds bounded shapes; §2.1 bench exemption |
| 257 | f745f7d | serat-extract-pdf worker (`lopdf`), page-text blocks, Encrypted kind |
| 272 | eeb86a3 | FR-STR-05 range-scan bench: typed range over 10k notes is an indexed scan under 100 ms (asserting) |
| 286 | a13a180 | status refresh 4 |
| 279 | ca76bb1 | PRD v1.19: SQ cost tiers, unresolved-link rule, the shapes NFR-PRF-05 binds |
| 284 | 9363551 | ADR-0024 Amendment 2: document metadata, block locators per format, Encrypted cached, versions |
| 287 | c48fbbd | DocumentMeta on Done with ceilings; PDF worker fills it; supervisor caches it |
| 295, 293 | 9088bb6 | ADR-0024 Amendment 3: cached extraction text served without a worker; architecture stream lines |
| 274 | 3d31cd0 | FR-VLT-12 brief B: NotLocal over IPC, hydrate on explicit open, not-local count, download leaks closed, serat-app clippy rule |
| 297 | 5a54305 | ADR-0022 Amendment 2: per-row gate exception; links-index lever for rollup-sorted bound shapes |
| 260 | d3e465d | extraction queue in serat-index: bounded groups (16 KiB / 500 blocks), single writer, cache first |
| 275a | 2418aed | ADR-0018 amendment: one explicit per-file hydrate with progress and cancel; three grants; no bulk download |
| 289 | 186957b | query-block screen spec, view-kind rules, index-state copy for queries |
