---
project: Serat
artifact: P2 plan
phase: 01-planning
owner: lead
status: adopted — owner "go" 2026-12-25 with D1–D7 decided as recommended (main aefca55) — P1 gate not yet reached; tasks in docs/01-planning/tasks-p2-structure.md
---

# P2 — Structure: types, SQ, writable tables — Plan

**Gate (charter §Milestones):** every Dataview query in the owner's vault is expressible in SQ; a cell edit survives the hostile tests (concurrent edit, undo/redo, crash mid-write); a phrase inside a PDF is findable from the note search box. Duration in the charter: 6–8 weeks. Each phase ends on its gate, not a date.

**What this document is.** The lead's plan for P2: the scope as the PRD states it, what already exists for it, the workstreams and their order, how the gate will be evidenced, the budgets that join CI, the risks carried in, the owner decisions the plan needs, and the first tasks. It became `tasks-p2-structure.md` and `status-p2-structure.md` on the owner's "go" (2026-12-25, #243).

## 1. Where P2 starts from

- **P1 is not closed.** The P1 gate (owner's week in the vault) has not been run, and the RM-1 scanner-on runs and the C-06 reading on NFR-PRF-01 are owed (`status-p1-editor.md`, refresh 17). P0 set the precedent of entering the next phase with the gate carried as a risk (owner, 2026-09-24). The same decision is asked here (§8, D1).
- **P1 numbers are the baseline.** The budgets P1 proved stay binding on every P2 merge (C-06, NFR-PRF-08, ADR-0019): a P2 index read path, parse step or query shape adds or updates the benchmark that measures it (working agreement 4). P2 adds no editor cost that NFR-PRF-02 would see without a scenario in the harness.
- **Two P2 pieces are already designed or started:** the theming study (#227, `docs/03-design/ui/theming-study.md`, an 11-task breakdown and 10 owner questions) and the Linux cold-start split (#219, RISK-016, pending by owner decision). FR-VLT-12 (online-only files) has its ADR (ADR-0018) and its P1 pieces (#143, #150).

## 2. Scope: the PRD's P2 items

The PRD (v1.23) tags 47 requirements P2: 33 Must, 13 Should, 1 Could. At kickoff it was 43; FR-BIN-20 was added later, and the owner moved FR-STR-12, FR-LNS-06 and the part of FR-LNS-05 they read in from P3 (2026-12-31, #362); PRD v1.23 finds that this part is the whole row. By area:

| Area | Must | Should / Could | Gate clause served |
|---|---|---|---|
| STR structure and query | FR-STR-01 type notes, FR-STR-02 schema registry, FR-STR-04 inline field indexing, FR-STR-05 typed values, FR-STR-06 SQ, FR-STR-07 static type checking, FR-STR-08 single-statement compilation, FR-STR-09 no code execution, FR-STR-10 embedded query blocks, FR-STR-12 rollups across links | — | Dataview parity |
| VIW views and write-back | FR-VIW-01 table view, FR-VIW-05 editable cells, FR-VIW-06 field-scoped patching, FR-VIW-07 stale range guard | FR-VIW-08 field creation order | Hostile cell edit |
| BIN binaries | FR-BIN-04 queryable, FR-BIN-05 extraction, FR-BIN-06 locators, FR-BIN-07 out-of-process, FR-BIN-08 cache, FR-BIN-09 never blocks, FR-BIN-10 graceful absence, FR-BIN-19 never rewritten | FR-BIN-13 Office rendering, FR-BIN-14 sheet view, FR-BIN-20 sheet rows as records | Phrase inside a PDF |
| NAV | FR-NAV-08 search over extracted content | FR-NAV-03 scoping, FR-NAV-05 unlinked mentions | Phrase inside a PDF |
| EDT | FR-EDT-05 inline field assistance, FR-EDT-08 unified undo | FR-EDT-04 block references, FR-EDT-06 slash commands, FR-EDT-09 split panes and tabs | Hostile cell edit (EDT-08) |
| VLT | FR-VLT-06 write-echo suppression, FR-VLT-12 online-only files | — | Hostile cell edit (VLT-06) |
| LNS / PLT | FR-LNS-05 task parsing, FR-LNS-06 task aggregation | FR-LNS-08 typed templates, FR-LNS-09 daily notes (Could), FR-PLT-05 settings as readable files | Dataview parity (LNS-05, LNS-06) |
| NFR | NFR-PRF-05 query latency, NFR-SEC-03 sandboxed extraction, NFR-REL-03 failure isolation, NFR-MNT-03 property-tested patcher | NFR-PRF-09 extraction budget, NFR-USE-03 light and dark themes | all three |

Constraints that P2 touches most: **C-03** (no JavaScript in the query path, one SQL statement, ADR-0010), **C-04** (writes patch byte ranges, ADR-0008), **C-01** (type notes, inline fields and `sq` blocks are plain Markdown a vault without Serat still reads), **C-02** (type registry, typed values and extraction cache are rebuildable or live outside `.serat/` by content hash). Dataview's JavaScript queries (`dataviewjs`) are outside SQ by C-03; the gate clause is read as "every Dataview query", not every `dataviewjs` block (§8, D3).

## 3. What exists and what is missing

**Exists on `main` (5a5064e):**

- ADR-0003 (field pivot by LEFT JOIN), ADR-0004 (extraction in a child process), ADR-0008 (byte-range patching), ADR-0010 (one SQL statement per query): accepted, design baseline 1.0. Architecture §Key flows "Query compilation" and "Binary extraction" give the rationale and the seven lowering passes.
- `schema/001_init.sql`: `notes`, `assets`, `blocks`, `fields` (typed value columns per §4.2), `links`, `tasks`, `blocks_fts`. The field pivot and the extraction block rows have their tables already; the type registry does not.
- `serat-parse` already parses frontmatter and `key:: value` inline fields (`frontmatter.rs`, `inline_fields.rs`); `serat-core` has `Field`, `FieldKind`, `FieldValue`, `FieldSource`. FR-STR-03 (frontmatter indexing) shipped in P1. The 20k benchmark vault carries 51,600 fenced `key:: value` decoys with a manifest count (TC-031).
- The write-echo suppressor already ships: `EchoGuard::record_echo(path, hash)` in `serat-index` records the hash **after** the index submit succeeds (architecture §Key flows save path, step 4, and §3.2 on why that order is the mechanism); FR-VLT-06 in P2 is its extension to view-originated writes and its verification, not a new design.
- Inline fields are already parsed with byte ranges (`inline_fields.rs`); what FR-STR-04 still needs is the index side (rows in `fields` from body positions, the fence exclusion asserted by TC-031) and FR-STR-05's coercion into the typed columns.
- The P1 search box (FR-NAV-02) over `blocks_fts`; the asset row, sidecar model (FR-BIN-02) and the PDF viewer transport (ADR-0017) that extraction and locators will attach to.
- The write path P2 extends: `serat-vault` atomic writes, ADR-0016 patch saves against a base hash, ADR-0020 parse-before-return, the save-tail phase tags (#207, #213).
- The hostile-test cases are already named in `docs/05-testing/test-plan.md`: TC-030 (NFR-MNT-03 property test), TC-031, TC-032 concurrent external edit, TC-033 undo/redo across a cell write-back, TC-034 crash mid-write, TC-035 (NFR-PRF-09), TC-036 (NFR-PRF-05).

**Missing (P2 produces):** the repo-ready design files `grammar/sq.ebnf`, `grammar/lowering.md`, `grammar/conformance.md` and `contracts/extractor.rs` (architecture cites them; none exists); the crates `serat-sq` and `serat-extract`; the type registry table and the P2 `assets` columns, added to `schema/001_init.sql` in place (ADR-0002: there is no migration file, the upgrade path is a rebuild, so `INDEX_VERSION` goes from 13 to 14; the extraction cache stays outside the index, as the schema file itself rules); the field patcher; the table view and its cell editor; the `sq` block widget in the editor; the extractor child process and the PDF extractor; the dark token set; NFR-PRF-05 and NFR-PRF-09 budget jobs; a P2 gate protocol.

## 4. Workstreams

Six workstreams. A, B, D and C.1 can start on day one; C's implementation depends on A and B; E and F are independent of the gate's critical path. Owners are the roles in `.claude/agents/`; sizes are S (under a day), M (a few days), L (about a week), as in the theming study.

### A — Types and fields (FR-STR-01, FR-STR-02, FR-STR-04, FR-STR-05; ADR-0003, C-01, C-02)

1. Architect: type-note format (fields, kinds, required, enumerations, defaults, order; all plain Markdown frontmatter), the registry's reload-within-one-second rule, the `schema/001_init.sql` additions (a `types` table; on `assets`, the extraction state, extractor version and content hash columns D.1 fixes; `INDEX_VERSION` 14), how a type binds to a note (frontmatter `type:` first; folder rules are P3). ADR candidate: "type notes are ordinary notes; the registry is a cache". S–M.
2. Product-analyst: FR-STR-01's acceptance criterion gains the kinds list and the coercion failures' behaviour (a value that will not coerce is indexed as text and reported, never dropped); US-09/US-10 Given/When/Then checked. S.
3. Rust-core-dev: `serat-index` type registry (load, validate, cache, reload on change through the existing watcher path), FR-STR-04 inline fields indexed from body positions with the fence exclusion (TC-031 asserts the 51,600 decoys produce zero fields), FR-STR-05 coercion into the three typed columns. M–L.
4. Test-engineer: TC-031 executes against the benchmark vault; a registry reload test (type note edited, dependent query re-typechecks within one second); FR-STR-05 coercion table test. S–M.

### B — SQ (FR-STR-06..10, NFR-PRF-05; ADR-0010, C-03)

1. Architect: `grammar/sq.ebnf`, `grammar/lowering.md` (the seven passes already described in architecture), `grammar/conformance.md` (one case per construct with expected rows, including the error position for FR-STR-07). This is the longest design item and gates B.3. L.
2. Rust-core-dev: new crate `serat-sq` (lexer, parser, typechecker against the registry, codegen to exactly one statement with a plan; no execution). Executing it is `serat-index`'s query API, which also serves `serat-mcp` later (architecture crate table). L.
3. Test-engineer: the conformance runner (`bench/sq-conformance`), the "exactly one statement" pin (a test that counts statements in the emitted SQL for every conformance case), TC-036 (500 rows over 20k notes under 100 ms p95) as a budget job in `budgets.yml` under ADR-0019 (asserted on `ubuntu-latest`, report-only on hosted Windows). M.
4. Tauri-app-dev: `query` command and the result-set contract in `contracts/ipc.rs` (rows with the originating note, field id and base hash per cell, which C needs), generated TypeScript. S–M.
5. Vue-frontend-dev: the fenced `sq` block renders its result in place as a block widget (FR-STR-10), read-only in this workstream; errors render at the offending token (FR-STR-07). M.
6. Dataview corpus: the owner exports every Dataview query from their vault, inline DQL included, and only copies without note names or paths enter the repo (§8, D2); test-engineer turns each into a conformance case or a listed gap. The gate's first clause is this list reaching zero gaps or an owner-accepted remainder. S to collect, ongoing to close.

### C — Writable tables (FR-VIW-01, FR-VIW-05..08, FR-EDT-08, FR-VLT-06, NFR-MNT-03; ADR-0008, C-04, C-05 not involved)

1. Architect: the patch contract for a field write (target range from the index, base hash, replacement bytes, result), the stale-range refusal and refresh (FR-VIW-07), append-in-type-order for a missing field (FR-VIW-08), the write-echo rule for view writes (FR-VLT-06: the shipped `(path, hash)` suppressor, recorded only after the submit succeeds per §3.2, covers the patcher's writes through the same save path; the task verifies it with a view-write test and rules the two consequences architecture §3.1.1 names), and how a view write enters the editor's undo stack when the note is open (FR-EDT-08). ADR-0008 is the baseline; an amendment if the contract changes it. M.
2. Rust-core-dev: the field patcher in `serat-vault` (byte range in, atomic write out, never re-serialise), the property test over a corpus of real notes (TC-030: no byte outside the range changes; the most important test in the plan), the view-write echo verification, the stale guard. L.
3. Frontend-designer: table view spec (typed columns, sort, cell edit affordance, stale-row state, error states) in `docs/03-design/ui`. S–M.
4. Vue-frontend-dev: FR-VIW-01 table view over the query result; FR-VIW-05 cell editing through the patch command; refresh on stale; unified undo with the open editor. L.
5. Test-engineer: the hostile suite TC-032 (concurrent external edit during a write), TC-033 (undo/redo across a cell write-back), TC-034 (crash mid-write leaves the file intact, run as a child process killed between write and rename), in CI. M.

### D — Extraction and binaries (FR-BIN-04..10, FR-BIN-19, FR-NAV-08, NFR-SEC-03, NFR-REL-03, NFR-PRF-09; ADR-0004, ADR-0005)

1. Architect: `contracts/extractor.rs` (the child-process protocol: input path and content hash, output block rows with locators, limits), the cache layout by content hash and extractor version outside the index so it survives a rebuild (FR-BIN-08, C-02), where the format parsers live (`serat-extract` owns registry, cache and supervision, not the parsing of any format, architecture §2.1: each format is a separate child binary or a sibling crate `serat-extract-<fmt>`), the orchestrator question architecture §2.1 reserves for P2 (extraction is "the second orchestrator that must not link SQLite"; the architect rules whether it lives in `serat-index` behind traits like the save path or justifies a `serat-pipeline` crate with an ADR), the format order (PDF first, RISK-009, then D6), and where `blocks` rows from binaries sit next to note blocks. M.
2. Rust-core-dev: new crate `serat-extract` (registry, cache, child-process supervision with wall clock, memory cap and no network: FR-BIN-07, NFR-SEC-03), the PDF extractor as the first child, then the remaining FR-BIN-05 formats (DOCX, PPTX, XLSX, CSV, EPUB, EML: FR-BIN-05 and FR-NAV-08 are Musts over all seven, so each is a task behind the same trait in D6's order, and any format not reached by M4 is an owner scope ruling, not a silent omission), FR-BIN-09 (the asset row is indexed before extraction completes; extraction runs on its own queue and budget), FR-BIN-10 (no extractor is still a typed asset row), NFR-REL-03 (one bad file never stops the vault). L.
3. Rust-core-dev: FR-NAV-08, the same search box returns extracted blocks with their locator; FR-BIN-04, assets with sidecar fields are rows SQ can return. M.
4. Test-engineer: a hostile binary corpus (truncated, zip bombs, a PDF that loops, a 900-page file), the no-network proof extended to the child (the P1 no-network harness, #20), NFR-PRF-09 as its own budget job never counted against NFR-PRF-04 (TC-035), the "phrase inside a PDF" acceptance on the owner's vault. M.
5. Vue-frontend-dev: search results show the locator and open the PDF viewer at the page (reuses the P1 transport); FR-BIN-13 Office rendering and FR-BIN-14 sheet view only after the Musts land (Should). M each.
6. Code-reviewer: FR-BIN-19 (never write into a binary) is a review check on every D branch, not a test.

### E — Editor and navigation (FR-EDT-05 Must; FR-EDT-04, FR-EDT-06, FR-EDT-09, FR-NAV-03, FR-NAV-05, FR-LNS-08, FR-LNS-09, FR-PLT-05 Should/Could)

1. Vue-frontend-dev: FR-EDT-05 inline field highlighting and field-name completion from the note's declared type (needs A.3's registry over IPC). M.
2. The Shoulds, in this order if time allows, each S–M: FR-NAV-03 search scoping (folder, type, tag; lens waits for P3), FR-EDT-04 block references, FR-EDT-06 slash commands, FR-NAV-05 unlinked mentions, FR-EDT-09 split panes and tabs, FR-LNS-08 typed templates, FR-PLT-05 settings as readable files (the TOML settings file from P1 already is; the task is the inspection and the documentation), FR-LNS-09 daily notes (Could). The owner allows FR-NAV-03, FR-EDT-04, FR-EDT-06, FR-NAV-05, FR-EDT-09 and FR-LNS-08 here, and FR-BIN-13, FR-BIN-14 and FR-BIN-20 in D, to slip from P2 (2026-12-31, #362); FR-PLT-05 and FR-LNS-09 are not covered by that decision.

### F — Platform carried from P1

1. NFR-USE-03 themes: the theming study's eleven tasks (ten P2, one P5) in its stated order; tasks 1 and 2 start immediately (task 2 is already on the list as #230; it also fixes three WCAG AA failures of the light theme, an NFR-USE-02 debt).
2. FR-VLT-12 online-only files (ADR-0018 is still **proposed**; its review by rust-core-dev, tauri-app-dev, vue-frontend-dev and test-engineer and the architect's acceptance are the first task, then the implementation; RISK-015): list, never download in the background, an explicit open downloads; the locality predicate from #143. M. Owner's week stays on a local vault until this lands.
3. #219 Linux cold start (RISK-016): the `s_shell` split with marks, then the webkit2gtk bootstrap and the post-paint tree listing. Pending by owner decision; proposed for the second half of P2. M.
4. Budgets: NFR-PRF-05 and NFR-PRF-09 jobs in `budgets.yml` (ADR-0019 rules apply: both get an `ubuntu-latest` asserting job; a Windows job starts `Always` and is report-only until ADR-0019 §2's three eligibility conditions are recorded for it — corrected 2026-12-25 after the #238 review), and the gate report's table gains the two rows. S.

## 5. Order and milestones

The critical path is **B.1 → B.2 → B.4 → C.1/C.2 → C.4 → C.5**, with A.3 feeding B.2's typechecker and D running beside it. Five milestones, each a merge state on `main`, not a date:

| Milestone | Means | Workstream items |
|---|---|---|
| M1 design ready | grammar, lowering, conformance, extractor contract, type-note format, patch contract merged; ADR amendments written | A.1, A.2, B.1, C.1, D.1 |
| M2 SQ reads | a fenced `sq` block renders a typed result from the registry; conformance runner green; TC-036 job measuring | A.3, A.4, B.2–B.5, F.4 |
| M3 cells write | a table cell writes back through the patcher; TC-030 and TC-032–034 green in CI; undo unified | C.2–C.5, FR-VLT-06 |
| M4 binaries | a PDF phrase is found from the search box with a locator; extractor sandboxed; cache survives a rebuild; TC-035 job measuring | D.2–D.5 |
| M5 gate | Dataview corpus at zero gaps or an owner-accepted remainder; the hostile suite green; the PDF clause demonstrated on the owner's vault; P2 gate report | B.6, gate protocol |

E and F run in the gaps; neither gates M5 except F.4 (the two budget jobs must exist before a budget-bearing merge, working agreement 4).

## 6. Gate protocol

Written by test-engineer as `docs/05-testing/p2-gate-protocol.md` before M2, mirroring the P1 protocol's shape:

1. **Dataview parity.** The owner's exported query list (D2) is the corpus; each entry is a conformance case with expected rows against a fixture, or a documented gap. Verdict: zero gaps, or every remaining gap accepted by the owner in writing with its reason (C-03 for `dataviewjs`, a shape SQ does not have such as rollups beyond one hop, or out of scope). One-hop rollups and task queries are P2 by owner decision (2026-12-31, #362).
2. **Hostile cell edit.** TC-030 property test (no byte outside the range changes, over the P1 corpus of real notes), TC-032, TC-033, TC-034 run in `ci.yml` on Linux and Windows and are gate-eligible like any test; a flake is a defect (NFR-PRF-08).
3. **Phrase inside a PDF.** Demonstrated on the owner's vault: a phrase the owner names, present only inside a PDF, returns from the search box with a page locator and opens at that page. Recorded with the locator and the run in the gate report.
4. **Budgets.** NFR-PRF-05 and NFR-PRF-09 have ubuntu-latest asserting jobs green on the gate head; P1's budgets unchanged (NFR-PRF-02 scenarios include a note with an `sq` block and a table).
5. **Compatibility.** NFR-CMP-01 day-7 checklist repeated: Obsidian reopens the vault after a week of P2 use with no configuration loss; type notes, inline fields and `sq` fences are plain text Obsidian renders as code.

## 7. Risks carried and added

| Risk | Bearing on P2 | Plan |
|---|---|---|
| RISK-001 write-back corrupts notes (Critical) | the whole of C | TC-030 before any cell write ships; hostile suite in CI; the patcher is the only writer of field ranges; the register's "git auto-commit before any view-originated write in first releases" is ruled in C.1 (keep, or replace with a pre-write copy; the recovery journal architecture.md names holds unsaved editor buffers, not pre-write copies of a note a view edited, so it does not substitute as it stands) and recorded, never dropped silently |
| RISK-004 binary parsing is an attack surface (High) | D | ADR-0004 child process with limits and no network; the no-network proof extended to the child; a hostile corpus |
| RISK-009 extractors are a long tail (Medium) | D | PDF first; the other six FR-BIN-05 formats behind the same trait in D6's order, and any not reached by M4 is an owner scope ruling (D.2); a format with no extractor still indexes (FR-BIN-10) |
| RISK-015 online-only files (ADR-0018) | F.2 | lands in P2; until then the owner's vault stays local |
| RISK-016 Linux cold start | F.3 (#219) | P2 fix by owner decision; timing D5 |
| RISK-017 checkpoint flush contention on Windows | C, D add write and extraction traffic | the FR-VLT-04 and prf03 excusal rules stand; extraction writes go through the same single writer and are budgeted apart (NFR-PRF-09) |
| New, proposed for the register: **Dataview expressiveness gap** | gate clause 1 | the corpus is collected first (D2) so the gap is known at M1, not M5; `dataviewjs` excluded by C-03 (D3) |
| New, proposed: **type registry reload races the indexer** | A.3 | reload goes through the single writer (ADR-0001); a query compiled against a stale registry is re-checked at execution and refused with the FR-STR-07 error, never run |

## 8. Owner decisions the plan needs

**Decided 2026-12-25.** The owner answered "answer D1 to D7" and then "go": every decision below is taken as recommended. D2 remains an owner action (the export). D4 takes the theming study's recommendations for all ten questions (System default; per machine; brand-ink dark ground; PDFs stay white; Obsidian themes (a) nothing; Q6 not applicable; indigo only; no named high-contrast theme, OS contrast and forced colours honoured in the P5 audit as the study places them; UI font size in P5; the Linux constant-script fallback only if the WebKitGTK probe fails, with architect and code-reviewer agreement per study §2). D6: the plan recommended CSV then DOCX; the lead proposed the full order CSV, DOCX, XLSX, PPTX, EPUB, EML on 2026-12-25 and the owner accepted it.

1. **D1 — Start P2 before the P1 gate?** Recommended: yes for design (A.1, B.1, C.1, D.1) and for F.1 and #230 now; implementation that changes the editor or the write path (C) waits for the owner's week to finish, so the week measures P1 as merged. The P0→P1 precedent applies.
2. **D2 — The Dataview corpus.** Export every Dataview query from the vault (the `dataview` and `dataviewjs` fenced blocks, and the inline DQL expressions) and keep that original private, because the repository is public. Only copies without note names or paths go into `bench/compat/dataview/`, as plain files. Without them the gate's first clause cannot be evidenced. Needed by M1. *(Changed by the owner on 2026-12-31, #362: this used to ask for the note path with each block and did not mention inline DQL.)*
3. **D3 — `dataviewjs`.** Confirm it is outside the gate clause (C-03 forbids JavaScript in the query path). Recommended: confirm, and record it in the charter's gate wording.
4. **D4 — Theming questions 1–10** from `docs/03-design/ui/theming-study.md` §8; questions 1 and 3 gate the dark token set (study task 1).
5. **D5 — #219 timing.** Second half of P2 (recommended) or deferred to P5.
6. **D6 — Format order after PDF.** DOCX/PPTX next, or CSV/XLSX next (sheets as data serves FR-BIN-14 and US-21)? Recommended: CSV first (smallest extractor, exercises FR-BIN-04 queryability), then DOCX.
7. **D7 — Online-only files.** FR-VLT-12 early in P2 (so the week-in-vault can move to the synced vault) or late. Recommended: early, after M1.

**Decided 2026-12-31 (#362).** The owner ruled on the P1 week, the D2 export, rollups and task queries, the Shoulds that may slip, and Obsidian reaches in the P2 week. The list is in `status-p2-structure.md`, *Owner decisions recorded during P2*, items 8 to 13. D1 stands for cell editing: the P1 week will be run, and cell editing waits for it. Later the same day the owner allowed other work on the editor and on how Serat saves before that week, including the query blocks already merged (item 15 of that list).

## 9. First tasks

Proposed task list on "go" (numbers continue the permanent scheme; #230 and #231 exist):

| # | Subject | Owner | Needs |
|---|---|---|---|
| 232 | `[P2/design] Type-note format, registry reload rule, 001_init.sql additions and INDEX_VERSION 14` (A.1) | architect | D1 |
| 233 | `[P2/design] grammar/sq.ebnf, grammar/lowering.md, grammar/conformance.md` (B.1) | architect | D1 |
| 234 | `[P2/design] Field patch contract: range, base hash, stale refusal, append order, write echo, unified undo` (C.1) | architect | D1 |
| 235 | `[P2/design] contracts/extractor.rs, cache layout, PDF first` (D.1) | architect | D1, D6 |
| 236 | `[P2/req] FR-STR-01 kinds and coercion-failure criterion; US-09/US-10 checked` (A.2) | product-analyst | 232 |
| 237 | `[P2/test] Dataview corpus intake and the conformance runner skeleton` (B.6, B.3) | test-engineer | D2, 233 |
| 238 | `[P2/test] P2 gate protocol` (§6) | test-engineer | 233, 234 |
| 239 | `[P2/design] Dark token set and theme-matrix contrast table` (theming task 1) | frontend-designer | D4 |
| 240 | `[P2/impl] Type registry, inline-field indexing with the fence exclusion, typed coercion` (A.3) | rust-core-dev | 232, 236 |
| 241 | `[P2/design+impl] Review and accept ADR-0018, then FR-VLT-12 online-only files` (F.2) | architect with the four implementing roles' review, then rust-core-dev and tauri-app-dev | D7 |
| 242 | `[P2/test] NFR-PRF-05 and NFR-PRF-09 budget jobs (ADR-0019)` (F.4) | test-engineer | 233 for the query shape, 235 for the extraction unit |

#230 (theming task 2) is on the shared task list, ready now, and needs no decision; it gets its `tasks-p2-structure.md` row on "go". Tasks for B.2 onward, C.2 onward and D.2 onward are opened when their design task merges, each citing its FR/NFR/US IDs and ADRs (working agreement 2).

## 10. What the lead does on "go"

Create `tasks-p2-structure.md` and `status-p2-structure.md` from §9 and §1; open the §9 tasks on the shared list with owners; spawn the four architect design tasks and #230 in parallel; ask the owner for D2's export; keep P1's status file open until the owner's week is recorded and the P1 gate report gets its verdict.
