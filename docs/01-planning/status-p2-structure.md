---
project: Serat
artifact: P2 status
phase: 01-planning
owner: lead
status: in progress — 2026-12-25 (refresh 3, main 22e5f25, #269) — M1 reached (#240 merged; D2 export owed); M2 started (#266 tests, #267 serat-sq); theming tasks 1–6 merged; sandbox spike #244 merged
---

# P2 — Structure: types, SQ, writable tables — Status

**Gate (charter §Milestones):** every Dataview query (DQL) in the owner's vault expressible in SQ; a cell edit survives the hostile tests; a phrase inside a PDF findable from the note search box. Protocol: `docs/05-testing/p2-gate-protocol.md` (#238, not yet written). Plan and milestones M1–M5: `docs/01-planning/plan-p2-structure.md`.

**Where P2 stands.** Started 2026-12-25 on the owner's "go" with the P1 gate not yet run (P1 status: `status-p1-editor.md`, refresh 17). Twenty-five P2 merges on the first day: the M1 design set (#232–#236, #245, #246), the type registry and inline fields (#240, INDEX_VERSION 14), the extractor sandbox spike (#244), theming tasks 1–6 (#239, #230, #250, #253, #264, #254), the gate protocol (#238) and the vitest CI job (#247). M1 is reached on the code side; the D2 export is the one owner item it still waits on. M2 is under way: A.4 tests (#266) and the `serat-sq` crate (#267). FR-VLT-12 (D7) started as brief A (#268) and is blocked on the ADR-0018 item 6 schema ruling (#270, INDEX_VERSION 15).

`main` == integration branch `claude/great-mccarthy-jywddn` == **22e5f25**. Every merge goes through the P1 gate script first (fmt, clippy `--all-targets -D warnings`, `cargo test --workspace`, the five doclint bins, the generated-TypeScript drift check, `vue-tsc`, `vitest`, the webview bundle rebuild) and pushes to both branches. The P1 gate's `cargo check -p serat-app --release` step, missing from the script rebuilt after the 2026-12-24 container loss, is restored from this merge on.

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
| M2 SQ reads | in progress: A.4 tests (#266) and the `serat-sq` compiler (#267) on branches; B.4 query command and B.5 block widget open when #267 merges; F.4 (#242) after B.4 |
| M3 cells write | not started (waits for the P1 week, D1) |
| M4 binaries | design closing: sandbox spike #244 merged (Linux confined; Windows needs AppContainer, macOS unrun); ADR-0024 Amendment 1 (#255) in review; D.2–D.5 are #256–#261 |
| M5 gate | protocol #238 merged; D2 export owed; owner questions in the protocol (inline DQL queries; non-trust Obsidian reaches) block GO |

## Owner-side items carried from P1

The week in the vault, the RM-1 scanner-on runs and the C-06 reading on NFR-PRF-01 (`status-p1-editor.md`). Deleting merged `task/*` branches on origin stays the owner's. New in P2: the D2 Dataview export into `bench/compat/dataview/` (blocks #237 and the gate population); a ruling on FR-STR-12, FR-LNS-06 and the read part of FR-LNS-05 moving into P2 Must for the gate's TASK clause (raised by #236); the two protocol questions from #238 (do inline DQL queries count; do non-trust Obsidian reaches fail P2). New since refresh 2: the Linux theme probe (theming study task 8: the GTK behaviour #253 and #254 handle from source only) and the #265 pre-paint decision; the ADR-0018 role objections (none raised by rust-core-dev in #268).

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
