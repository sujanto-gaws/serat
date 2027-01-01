---
project: Serat
artifact: P2 status
phase: 01-planning
owner: lead
status: in progress — 2026-12-30 (refresh 10, main 1b84779, #345) — M1 reached (D2 export owed); M2 merged but not at its gate: NFR-PRF-05 is red on hosted Windows (tag row, #344; mid-size sum rollups, #343 and #332); NFR-PRF-02 passes on hosted runners, the RM-1 run owed; FR-VLT-12 briefs A–C merged; M4: all seven D6 formats merged under ADR-0024 Amendments 1–8; ci on main green again at 9d5643f after being red since 2026-12-24 (#337)
---

# P2 — Structure: types, SQ, writable tables — Status

**Gate (charter §Milestones):** every Dataview query (DQL) in the owner's vault expressible in SQ; a cell edit survives the hostile tests; a phrase inside a PDF findable from the note search box. Protocol: `docs/05-testing/p2-gate-protocol.md` (#238). Plan and milestones M1–M5: `docs/01-planning/plan-p2-structure.md`.

**Where P2 stands.** Started 2026-12-25 on the owner's "go" with the P1 gate not yet run (P1 status: `status-p1-editor.md`, refresh 17). One hundred and three P2 merges so far. The M1 design set, the type registry and inline fields (#240; INDEX_VERSION 14 → 18 through #251, #270, #277 and #297 PR 1), theming tasks 1–6, the gate protocol (#238) and the vitest job (#247) are merged. M2: the `serat-sq` compiler (#267), the executor with cost tiers (#276), the conformance runner (#278), the rulings (#273, #281), PRD v1.19 (#279), the query-block spec (#289), the `query` command (#285), the paging lowering with the estimate fixes (#280, #282, #283), the fenced `sq` block widget (#288) and its follow-ups (#291: sortable headers by kind, gallery, `#heading` targets, fences in lists and quotes, roving focus) are merged; callout fences and `#^block` targets (#308) are merged. The NFR-PRF-05 rollup-sort breach found by #242 is ruled and lowered: ADR-0022 Amendment 2 (#297, accepted; PR 1 links index, PR 2 lowering: p95 folder-out 147→53 ms, folder-in 207→37, type-in 146→6) and PRD v1.20 (#298: value, filtered and task rollup sorts are estimate-and-warn, #301, merged: folder and link sources priced by real counts, a 10-note folder 1,140,000 → 570 estimated lookups, the estimate itself under 0.4 ms; PRD v1.21 (#330) drops the interim wording). The predicted mid-size miss is measured (sum rollups sorted over 1,794/2,792-note folders: 177/187 ms p95 at estimates 102k/159k, bound and over 100 ms) and ADR-0022 Amendment 3 (#331) rules option 3 into P2: early rollups run in one grouped pass, still one statement (#332, rows asserted only after hosted figures), hub sources priced by real links (#333, PRD consequence #334, near-tier row #335); F.4 (#242) is merged with 22 gated rows and no owed row; its hosted figures are in the next section. The widget's own draw breached NFR-PRF-02 on the #290 harness (100-row cached draw p50/p95 24/32 ms; 500-row first paint up to 133 ms; the draw, not load): the chunked draw (#309, merged) brought the cached-100 draw to 97–99% on time and the fresh-500 first paint to p95 27 ms; the windowed rows (#319, merged, with the #326 spec rulings: no-wrap cells, a 24-line box with a count line) pass all three scenarios on a quiet machine (cached-100 99.8/99.8%, typing 98.6/97.4%, mid-draw 90–96%), while a loaded machine stays INDETERMINATE; the hosted sitting now passes too (next section). FR-VLT-12 (D7): briefs A, B and C (#268, #274, #275, #296) are merged under ADR-0018 as amended (one explicit per-file `hydrate` with progress and cancel), with the online-only spec (#304) and its rulings (#312); the embed marker (#303), the flag retirement (#299) and the size line (#305, `total_bytes` from metadata) are merged. M4: the PDF worker (#257), document metadata (#284, #287), ADR-0024 Amendments 3 and 4 (#295, #311), the extraction queue (#260), its app wiring (#294), the strip's extraction state (#261, with the #306 placement rule) and the CSV worker (#292) are merged; the DOCX (#307, Amendment 4), XLSX (#314, Amendment 5 #316), PPTX (#320, Amendment 6 #321), EPUB (#323, Amendment 7 #325) and EML (#324, Amendment 8 #327) workers are merged, so all seven D6 formats extract under one contract; each later format went through two or three review rounds, and the fixes were real (a wrong entity table in quick-xml, budgets uncharged on error paths, a quadratic HTML fallback). Settings problems reach the strip (#263). cargo-deny is clean on main (#310) and chrono is gone from serat-app (#313, jiff). Two timing races the gates exposed are fixed: the supervisor tests' 400 ms clock (#317) and a real one, the extraction clean-up at close skipped when a worker's claim outlived its result (#318). The owner's "go" items are listed under owner-side items.

`main` == integration branch `claude/great-mccarthy-jywddn` == **1b84779**. Every merge goes through the local gate first: fmt, clippy `--all-targets -D warnings`, the windows-gnu compile check (added with #337), `cargo test --workspace`, the five doclint bins, the generated-TypeScript drift check, `vue-tsc`, `vitest` and the webview bundle rebuild. It then pushes to both branches. The local gate runs on Linux only, so a merge counts as done only when its hosted `ci` run on `main` passes.

**Since refresh 10.** This file's figures and milestone rows are of 1b84779. The tag index and its benchmark (#343, #347) merged at ccf5102 on 2026-12-31, which supersedes #344. Three P2 Musts had no task until 2026-12-31: search over extracted text with its locator, opening a hit at that locator (FR-NAV-08, FR-BIN-06; #363, #364) and field assistance in the editor (FR-EDT-05; #365, #366). Extraction on Windows also stays off until #258 lands, so gate clause 3 cannot pass there yet. `tasks-p2-structure.md` has the current rows.

## Correction: hosted runs, 2026-12-24 to 2026-12-30

**The refreshes up to 9 called merges verified while hosted `ci` was failing on every push to `main`.** The last green run was 499 (34cfcb8, 2026-11-27); run 500 (5a5064e, 2026-12-24) and every later one failed, until run 52796541463 on 9d5643f. The lead read only the local Linux gate. Those refreshes were also wrong that a first hosted `budgets.yml` dispatch was owed: `ci.yml` and `budgets.yml` run on every push to `main`.

What the red runs hid, all fixed at 9d5643f:

- A Linux-only constant in `serat-extract` broke every Windows build (#337). Behind it were stale Windows-only assertions, a test that deleted an open `index.db`, and two fixtures that spelled the vault path differently from the app. No product fault was found in them.
- Three security advisories in zbus and zvariant (#340).
- A watcher test that depended on the clock (#342). It had not been hidden; it failed once on the way back to green.

What the hosted budgets show (NFR-PRF-05, 100 ms p95 on 20k notes, windows-latest):

| Row | Run and commit | p95 | State |
|---|---|---|---|
| `open-tasks-sort-by-note-field` | 566, 569, 571 and 572, before #338 | 125–153 ms | fixed by #338; 76.5 ms in run 52800681610 on bd49bb9 |
| `tag` | 52800681610 on bd49bb9 | 100.5 ms | fixed by the tag index (#343, ccf5102): 32.9 and 49.4 ms on the merged branch |
| `range-sum-rollup-inbox`, `-meetings` | 52800681610 on bd49bb9 | 352.2, 288.0 ms | reported, not yet asserted; #343, then #332 |
| `all-notes-sort-by-field`, `group-by-two-keys` | 52800681610 on bd49bb9 | 92.9, 91.0 ms | pass, near the limit; #344 checks them |

With #332 alone the two range rows, and an `in` row it adds, read 118.5 to 131.6 ms (run 52781415522), so ADR-0022 Amendment 4 (#339) adds the wider index (#343). It predicts 80 to 98 ms for the slowest row. The first two hosted runs of #332's head must pass; if one misses, the choice goes to the owner.

NFR-PRF-02 passes in every hosted scenario (run 52785238351, headless Chromium on Linux: 99.2 to 100% on time, the query-block scenarios included). These jobs are report-only; the gate still needs the WebView2 run on RM-1.

NFR-PRF-03 failed once in this period, as INDETERMINATE and not as a breach (run 51840398887 on b6263f1): p95 was 1.3 ms over 1,000 saves, and one save took 78.3 ms, of which 75.8 was the disk sync. Later runs pass.

## Owner decisions recorded during P2

1. D1: start P2 design, theming and #230 before the P1 week; workstream C implementation waits for the week (2026-12-25).
2. D2: the owner exports every Dataview query before M1 closes (owed). Changed by item 10: the original stays private.
3. D3: `dataviewjs` is outside the gate by C-03; the charter gate reads "Dataview query (DQL)".
4. D4: theming study questions 1–10 answered as the study recommends (plan §8).
5. D5: #219 Linux cold start in the second half of P2, after M2.
6. D6: extractor order PDF, then CSV, DOCX, XLSX, PPTX, EPUB, EML (the lead's full ordering, accepted by the owner; the plan recommended only the first two).
7. D7: FR-VLT-12 early, right after M1, with ADR-0018's review and acceptance first.

Items 8 to 13 were decided on 2026-12-31 (#362):

8. The tag index (#343) and the tag test (#347) merge into `main` although the save condition of ADR-0022 Amendment 5 was missed. Both misses are recorded: 64.8 ms (run 52826203772) and 52.2 ms (run 52847591229) p95 against 50 ms, on hosted Windows, for a note with 200 tags. Without the index the same sittings read 68.1 and 52.5 ms. A third valid run passed (52826174913, 24.3 ms at worst).
9. The P1 week will be run, not waived. Cell editing (workstream C) keeps waiting for it, as D1 says. There is no start date yet.
10. The Dataview export (D2): the original stays private, because the repository is public. Only copies without note names or paths go into it. Inline DQL expressions are part of the export (gate protocol open question 1: yes). The export is still the owner's to do.
11. Rollups and task queries belong in P2, as the PRD's open question recommended: FR-STR-12, FR-LNS-06 and the part of FR-LNS-05 they read.
12. These Shoulds may slip from P2: FR-NAV-03, FR-EDT-04, FR-EDT-06, FR-NAV-05, FR-EDT-09, FR-LNS-08, FR-BIN-13, FR-BIN-14 and FR-BIN-20.
13. A reach for Obsidian during the P2 week fails it only when the reason is not trusting Serat with a note (gate protocol open question 3: no, as the protocol says).

Also decided on 2026-12-31 (#374):

14. The editor saves at least every 2 seconds while the user types, before the P1 week. The alternative offered, losing no typing at all by bringing FR-PLT-04 forward from P5, was not chosen. The answer covers this change only. Whether other editor work may go ahead before the P1 week was answered later the same day (item 15). What happens to text that is not saved for another reason (a refused or conflicting save, a table cell edit still held) is still open.
15. Work on the editor and on how Serat saves, **except cell editing**, may go ahead before the P1 week. That includes the query blocks already merged (#288, #291). The question was: "May work on the editor and on how Serat saves, except cell editing, go ahead before your phase 1 week, including the query blocks already merged?" The owner's answer: "Allow this work."
    - This changes D1 for that work. The merged query blocks are therefore no open breach of D1 (gate protocol, section 3).
    - Cell editing still waits until the P1 week has finished (item 9).
    - Where a design document says that editor or save work waits for the owner's answer on D1, this item is that answer, cell editing excepted.
    - The answer waives no gate, limit, review or test, and says nothing about the start of the week.

Also decided on 2026-12-31 (#258):

16. Serat may use the packages `win-custody` and `windows-service` for the Windows document sandbox. The question was: "May Serat use the packages `win-custody` and `windows-service` for the Windows document sandbox?" The owner's answer: "Allow both packages".
    - It covers the pinned versions 0.1.7 and 0.8.1, for this sandbox only. A newer version is read again before it is taken (ADR-0024 Amendment 9 §3).
    - It did not answer the question about the one `unsafe` line that keeps Windows from saving a crashed worker's memory. Item 17 does.
    - No Windows release may extract documents yet. Still owed: the hosted run on the merged head, the reason for a refusal shown in the app (#386), that line or another way, and the desktop session (#375).

Decided on 2027-01-01 (#258):

17. The Windows document reader may contain one line marked `unsafe`: the `SetErrorMode` call of ADR-0024 Amendment 9, "The proposal". The question was: "May the Windows document reader contain this one "unsafe" line, which stops Windows from saving crash files with document text?" The owner's answer: "Allow the line".
    - It answers that question only. It covers this one call, and building and merging it. No other `unsafe` code is allowed.
    - The amendment's other conditions stay as they are, among them the tests of that line and the session on a real PC (#375) before a Windows release reads documents.

## Milestones

| Milestone | State |
|---|---|
| M1 design ready | **reached** 22e5f25: ADR-0021 (+Amendment 1), ADR-0022, ADR-0008 Amendment 1, ADR-0024 merged, PRD v1.16 and v1.17 merged, A.3 (#240) merged; the D2 export (owner) is the one open item |
| M2 SQ reads | merged, NFR-PRF-05 red on hosted Windows (#344, #343, #332): #266, #267, #276, #278, #273, #277, #281, #279, #289, #285, #280/#282/#283, #288, #291 merged; #297 PR 1 + PR 2 and PRD v1.20 (#298) rule and lower the rollup-sort shapes; the widget draw budget (#290 → #309 → #319, all merged) passes NFR-PRF-02 on hosted runners, RM-1 owed; B.6 waits on D2; #301 merged and ADR-0022 Amendment 3 (#331) sends the mid-size sum-rollup class to a grouped pass (#332, #333), with the wider index of Amendment 4 (#339, #343); #338 merged |
| M3 cells write | not started (waits for the P1 week, D1) |
| M4 binaries | PDF and CSV paths complete to the index and the strip: #244, #255, #256, #257, #284, #287, #295, #260, #294, #292, #261 (+#306) merged; DOCX, XLSX, PPTX, EPUB and EML (#307, #314, #320, #323, #324) merged under ADR-0024 Amendments 4–8 (#311, #316, #321, #325, #327): all seven D6 formats are in; Windows/macOS confinement (#258, #259) wait for runs |
| M5 gate | protocol #238 merged, §2.4 per-row exception (#297) and PRD v1.20 (#298) applied by #242 (merged, 22 gated rows); D2 export owed; the protocol's two owner questions are answered (2026-12-31); NFR-PRF-05 must be green on hosted Windows (#344, #343, #332); NFR-PRF-02 owes its RM-1 run |

## Owner-side items carried from P1

The week in the vault, the RM-1 scanner-on runs and the C-06 reading on NFR-PRF-01 (`status-p1-editor.md`). Deleting merged `task/*` branches on origin stays the owner's. New in P2: the D2 Dataview export, whose original stays private (blocks #237 and the gate population); the start date of the P1 week. Answered on 2026-12-31 (items 9 to 13 above): the phase of FR-STR-12, FR-LNS-06 and the read part of FR-LNS-05, and the two protocol questions from #238. New since refresh 2: the Linux theme probe (theming study task 8: the GTK behaviour #253 and #254 handle from source only) and the #265 pre-paint decision; the ADR-0018 role objections (none raised by rust-core-dev in #268 or tauri-app-dev in #274). No longer owed, read from hosted runs in refresh 10: a `budgets.yml` dispatch; #272 `prf05-range-scan` (passes on both runners, run 52800681610); #278 conformance on Windows (passes, ci run 52789215348). Still open: the role objections to ADR-0018 are still owed by vue-frontend-dev and test-engineer; the two `windows_vault.rs` tests that need an online-only OneDrive file are skipped on hosted runners (the other tests in those files pass, ci run 52789215348).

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
| 285 | 4928d6c | `query` Tauri command: QueryService per vault, off-thread run, QueryAnswer with anchors, cost and link warnings |
| 280 | 23ad002 | paging lowering before pivoting; estimate prices task rollups (#282); unused grouped lets dropped (#283) |
| 297 | a0508f2 | PR 1: links index widened, ix_notes_not_local, INDEX_VERSION 18 |
| 298 | e89faa5 | PRD v1.20: value, filtered and task rollup sorts estimate-and-warn; #301 precondition |
| 302 | 476719b | status refresh 5 |
| 304 | de6222a | online-only file spec: glyph, copy, hydrate progress and cancel, embed marker |
| 263 | e604d39 | settings problems reach the status strip; replaced values listed |
| 294 | 5da659d | serat-app starts and stops the extraction queue, cleans the cache, reports the state |
| 275 | 35a106b | FR-VLT-12 brief C, IPC half: not_local_list, hydrate with progress and cancel |
| 288 | f8eae78 | fenced `sq` block widget: query through IPC, four view kinds, warnings and refusals inline |
| 297 | 10944bc | PR 2: ADR-0022 Amendment 2 lowering for rollup-sorted bound shapes; small-cap arm; differential test |
| 292 | 7190f31 | serat-extract CSV worker: sniffed delimiter, row-window blocks with range locators, header meta |
| 261 | 7a05992 | status strip shows extraction off or unavailable with the reason; #306 placement rule and dismiss action |
| 298 | d6d5503 | ADR-0022 note: Amendment 2 accepted, NO-GO replaced, #301 precondition, decision-4 pointer |
| 296 | 2acb2ec | FR-VLT-12 brief C, UI half: online-only marks in the tree, not-local list, hydrate with progress and cancel |
| 242 | 1f10cb6 | NFR-PRF-05 and NFR-PRF-09 budget jobs: 22 gated rows, `sq-lowering-diff` job, §2.4 aligned with PRD v1.20 |
| 291 | e4f2a65 | query block follow-ups: sortable headers by kind, gallery, `#heading` targets, fences in lists and quotes, roving focus |
| 311 | 3df6377 | ADR-0024 Amendment 4: DOCX locator, heading, cap and zip-entry rulings |
| 312 | 9c369b7 | online-only spec rulings: no-viewer binary downloads in place; note embeds probe with asset_info |
| 290 | 779b9d0 | NFR-PRF-02 scenarios for the sq block widget: the draw breaches the budget (→ #309) |
| 310 | 0989dfa | cargo-deny clean again: rustix, serde_json, libc bumped; chrono ignored pending #313 |
| 303 | 65f93ac | online-only marker with Download inside embeds and previews; split-preview probe cache |
| 307 | c7307f8 | DOCX worker: paragraph, heading and table blocks under `sec:n`; zip 9.10.1 |
| 315 | 6f631f4 | status refresh 6 |
| 299 | c84e6c8 | `hydrate: true` arguments retired; `Vault::hydrate` wrapper removed |
| 313 | f896a1a | serat-app uses jiff; the chrono deny ignore dropped |
| 316 | a5e030e | ADR-0024 Amendment 5: XLSX ceilings, all-sheets budget, time-only formats, date ids |
| 305 | 729571d | `vault://hydrating` carries `total_bytes`; the progress line shows size and remaining |
| 317 | b6b3133 | supervisor tests no longer race a 400 ms wall clock |
| 314 | 376cc0c | XLSX worker: row-window blocks per sheet, shared strings, dates by number format, ceilings |
| 318 | 02d3518 | extraction clean-up at close judged once the worker threads have stopped |
| 309 | b644751 | query block draws in ~5 ms chunks after the first screen; cached-100 on time |
| 321 | a4fa912 | ADR-0024 Amendment 6: PPTX rulings |
| 322 | f37e32f | status refresh 7 |
| 320 | ad8e841 | PPTX worker: one block set per slide under `s:n`, notes, tables, grouped shapes, ceilings |
| 326 | bf90ca2 | query block spec: windowed-table rulings |
| 325 | 8db1ba7 | ADR-0024 Amendment 7: EPUB rulings |
| 323 | cd83127 | EPUB worker: spine items under `sec:n`, own entity table, damaged items stop alone, ceilings |
| 327 | b4dc12e | ADR-0024 Amendment 8: EML rulings |
| 319 | 45fc764 | query block windows its table rows; NFR-PRF-02 scenarios pass on a quiet machine |
| 324 | e2bafa6 | EML worker: headers to metadata, plain-or-HTML body, attachment blocks, ceilings — the seventh and last D6 format |
| 328 | b99ff11 | status refresh 8 |
| 308 | 1fd2640 | query block: `sq` fences inside callouts; `#^block` targets |
| 300 | b6263f1 | typography tests finish the parse first (vitest flake under load) |
| 330 | f04753d | PRD v1.21: NFR-PRF-05 post-#301 estimate condition |
| 301 | 39151c8 | estimate() prices folder and link sources by real counts; mid-size rollup row reported |
| 329 | ef54518 | blockWidgets and queryCallout tests wait for the parse through the shared helper |
| 331 | a913c05 | ADR-0022 Amendment 3: grouped pass for early rollups; hub pricing by real links |
| 336 | 5579b0b | status refresh 9 |
| 337, 340, 342 | 9d5643f | Windows builds and tests again; zbus and zvariant advisories; watcher tests off the clock. One combined merge (branch `task/p2-341-ci-green`) |
| 338 | bd49bb9 | open tasks sorted by a note field: the note's fields joined once per note |
| 339 | 1b84779 | ADR-0022 Amendment 4: wider fields index, neighbours in id order |
