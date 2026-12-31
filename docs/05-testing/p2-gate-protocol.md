---
project: Serat
artifact: P2 gate protocol
phase: 05-testing
owner: test-engineer
serves: FR-STR-01, FR-STR-06, FR-STR-07, FR-STR-08, FR-STR-09, FR-STR-10, FR-VIW-05, FR-VIW-06, FR-VIW-07, FR-VIW-08, FR-EDT-08, FR-VLT-06, FR-NAV-08, FR-BIN-05, FR-BIN-06, FR-BIN-07, FR-BIN-08, FR-BIN-09, FR-BIN-10, FR-BIN-19, FR-STR-12, FR-LNS-05, FR-LNS-06, US-09, US-15, US-28, NFR-PRF-05, NFR-PRF-09, NFR-MNT-03, NFR-REL-01, NFR-REL-03, NFR-SEC-03, NFR-CMP-01, NFR-CMP-02, NFR-USE-03, US-11, US-12, US-13, US-14, US-38
cites: C-03, C-04, C-06, ADR-0008, ADR-0010, ADR-0019, ADR-0022, ADR-0024
---

# P2 Gate Protocol

**The gate (charter §Milestones):** every Dataview query (DQL) in the owner's vault is expressible in SQ; a cell edit survives the hostile tests (concurrent edit, undo/redo, crash mid-write); a phrase inside a PDF is findable from the note search box.

This protocol applies plan §6 (`docs/01-planning/plan-p2-structure.md`) and follows the shape of `p1-gate-protocol.md`. It is written before the implementation, so much of what it names does not exist yet. Such paths are marked *(planned)*. A check that cannot be run at the gate is reported as **not witnessed**, never as passed.

All evidence is taken on one **gate head**, a single commit on `main` named in the report. A later merge that touches a clause's code means that clause's evidence is taken again.

## 1. What counts as a Dataview query

- **DQL only:** a fenced `dataview` block or an inline DQL expression (`= this.x`). `dataviewjs` blocks and inline `$=` expressions are JavaScript, which C-03 forbids; owner decision D3 puts them outside the gate. They are counted and listed in the report by number, and they decide nothing.
- **The population is the owner's export** (D2): every DQL block and every inline DQL expression in the vault. The original export stays private, because the repository is public. Only copies without note names or paths go into `bench/compat/dataview/` *(planned)*, as plain files (owner, 2026-12-31, #362; section 1.1). The population is not the DQL language, not the conformance fixture and not the mapping table.
- **Completeness is checked.** The owner states that the export holds every DQL block and every inline DQL expression in the vault. The report records, as numbers only, the `dataview` fences and the inline `=` expressions found in the vault on the day of export, each beside the number of entries of that kind, and the `dataviewjs` fences and `$=` expressions counted apart. Identical query texts may share one case, and every occurrence is still counted.
- **The corpus is frozen** at a commit named in the report. A query the owner writes later, including during the week of section 3, is added to the corpus and judged like the others.
- **Inline DQL is in the population** (owner, 2026-12-31, open question 1). Its only entry in `conformance.md` §5.2 is the gap `inline-query`: "A rendering feature, not a query. FR-STR-10 covers fenced blocks". So as the list stands, every inline expression ends as a gap under that name, whatever it computes, because SQ renders fenced blocks only. An `sq` block that returns the same value does not map it, since it does not put the value into the prose. If the vault holds any, GO therefore needs the owner's written acceptance of `inline-query` for those entries, unless Serat gains an inline rendering, which no P2 requirement asks for today. Neither is decided here. An expression that also falls under another gap (for example `date-format`) is recorded under both, so that accepting one hides nothing.

Each entry ends in exactly one of these states:

| State | Means |
|---|---|
| **mapped** | An SQ query exists, it is a conformance case with expected rows against a synthetic fixture, and the case passes |
| **gap** | No SQ shape returns what the query returns. The entry names a gap from `grammar/conformance.md` §5.2. A query that fits no listed name gets a new row there in the same change |
| **unclassified** | Not yet done. Any such entry at the gate is NO-GO |

**A near match is a gap.** `conformance.md` §5.1 states where SQ and DQL differ (missing values in comparisons, sort order of missing values, substring `contains`, ASCII case, what `folder:` returns). If such a difference changes the rows of a corpus query, the entry is a gap, not mapped. Accepting and approximating is the option ADR-0022 rejects.

**A gap is accepted only by the owner, in writing, with its reason** (ADR-0022, plan §6). Neither the test-engineer nor the architect can accept one. The acceptance is per gap name and lists the entries it covers. An entry added later under an accepted name needs the owner to extend the list. Acceptance records that the owner can do without it; it does not turn the gap into a pass.

Fixtures are synthetic. No note content from the owner's vault is copied into the repository to build one.

### 1.1 The copies

The owner decided that the original stays private and that only copies without note names or paths go into the repository. **The procedure below is the test-engineer's way of doing that, not an owner decision.** It can be changed without a ruling as long as the decision still holds.

- **Where it runs.** The tool `bench/dataview-export` runs on the owner's machine. It reads the vault and writes the private originals, a private map and the copies. The private files (originals, map, the leak check's hit list and the text-search output) hold real names: they are kept in a folder outside any checkout and outside any Obsidian vault, which every command of the tool checks, and never enter the repository, a CI job or a report.
- **Everywhere else, numbers and placeholders only.** A name can also leak through a commit message, a branch name, pull request text, a new gap row in `conformance.md` §5.2, a fixture, the corpus table or the owner's written acceptances. All of these use numbers and placeholders only, and the leak check runs on them too.
- **Only the owner can check** the backwards proof and the counts below, because only the owner has the originals.
- **`dataviewjs` blocks** and `$=` expressions are counted only, never copied.
- **Numbers.** Each occurrence gets a number (`q001`, `q002`, ...), never reused. The private map records, for each number, the note it came from and its place there. Only the owner can turn a number back into a note.
- **What is replaced.** Every note name, folder name, path, heading or block reference in a link, and alias that names a note, wherever it stands: a `FROM` source, a `[[link]]`, a string such as `file.name = "..."`, a column heading, a comment. Every other string, link, tag and comment is replaced too, and in a regular expression every run of letters and digits. Left readable are dates, durations, date formats, type names, strings without a letter or digit, and the values Dataview itself gives (`file.ext = "md"`, the type of a link), each unless it is also a name in the vault, and then it is replaced. A date used as a note name becomes another date. The owner can also have a field name or a number replaced.
- **What keeps the shape.** A placeholder is a numbered name (`Name0017`), numbered in an order drawn from the operating system, so it shows nothing of the letters, length, capitals, spaces, apostrophes or alphabetical place of its original. **As little is kept as possible, because field names stay readable:** a short value can be guessed, and anything kept about which text holds which would confirm the guess inside names. Kept are equality, difference of case, the number of path segments, and an escaped `\"` for syntax. Only for a text that a function searches for (`contains`, `startswith`, `endswith`, `regexmatch` and the like) is it also kept where it stands as whole words in another text **of the same query**, and whether it has a non-ASCII letter; the review list shows every such pair that remains, so the owner is asked. **Where such a text matches inside a word or in another case, the copy cannot show the behaviour:** the manifest marks the query and the review list asks the owner about it by number, and the SQ case for such an entry builds its own fixture for the partial match. **Sort order is not kept** either: the manifest marks every query that sorts, takes a minimum or maximum, or orders a string or link, and its SQ case states its own expected order. Where keeping the meaning would mean leaving a name readable, the name is replaced and the review list asks. Keywords, functions, field names and layout are not touched; the owner reviews what stays readable before anything is copied. A comment (`//` anywhere outside a string) becomes `comment N`.
- **Facts the text does not carry** are recorded beside the number in a manifest: whether a quoted source is a folder or one file (they map to different SQ), whether the query reads `this`, whether its result can depend on the order of replaced names, whether a searched text matches in a way the copy cannot show, its kind (block or inline), and which occurrences share a copy.
- **Proof of the same shape.** The script applies the map backwards to each copy, and the result must equal the private original (the query text, with LF line endings and without its list or quote prefix) byte for byte. Replacements are made only in strings, links, tags, comments and the words or numbers the owner chose to hide. The owner reports only how many numbers passed, out of how many.
- **Leak check.** Before a commit, and before anything is pushed or posted, the tool searches the copies, the manifest, the SQ written from them and the other texts named above for every note name and folder name in the vault as it is at that moment, every word of three letters or more in those names, and every original in the private map: fragments (`contains(file.name, "Acme")`), headings, block references, aliases, attachment names, and links to notes that no longer exist or never did. It searches the contents of files and their paths. Names of three characters or more, and any name that is not ASCII, are found inside longer words too. The search ignores case, accents (and finds `ae oe ue aa oe` for `ä ö ü å ø`, either way round), letters such as `ø` and `ß` written plain, compatibility forms (full-width letters, ligatures), line breaks and other white space, and zero-width characters, and reads percent, `\u` and HTML entity escapes. It reads UTF-8 and UTF-16 and refuses a file it cannot read. If the vault is no longer where it was, or has lost most of its names, the result is not a clean one. The owner judges each hit (a note called `status` and a field called `status` is not a leak). Nothing is committed with a hit unjudged. **A clean result is not proof:** a name misspelt, abbreviated or broken mid-word, and private text that is no name and was in no query, pass it (the tool's README lists the limits).
- **Completeness.** The tool counts the vault's `dataview` fences (backtick and tilde, inside callouts and lists too) and its inline expressions, using the inline prefixes set in Dataview's settings. The owner checks both counts against a plain text search of the vault and explains any difference (a fence quoted inside another fence is not a query). The report has the numbers, not the search output. Canvas text cards are read too. Linked folders, files only in iCloud and files that are not text are counted and listed as not read; the export is not complete until the owner has dealt with them. A query block that is never closed, or holds another fence, stops the export.

## 2. Evidence per clause

### 2.1 Clause 1: Dataview parity (FR-STR-06..10, US-11, US-12, US-13)

1. **Corpus table:** every entry by number with its state, SQ text (with the copy's placeholders) or gap name, and the owner's acceptance.
2. **Conformance runner** `bench/sq-conformance` (#278), run on the gate head under `conformance.md` §1. It builds the fixture through serat-index, not from the prototype that generated the expected blocks. Every query case, refused case (code and position), warning case, provenance case (§4) and limit case (lowering.md §8) passes, and so do the corpus cases. The report states counts read from the run, not from the headings: it is the table `cargo run -p sq-conformance` prints (`TZ=UTC`), which the CI job `sq-conformance` writes to its summary. Owed cases are listed by task and are not passes. Until the executor (#276) is what runs the statement, the report says so.
3. **One statement** (FR-STR-08, ADR-0010): the runner asserts that every compiled case leaves no remaining text after prepare.
4. **No code execution** (FR-STR-09, C-03): Inspect. code-reviewer records that no grammar production admits user code and no evaluator or registered SQLite function is on the query path.
5. **Embedded blocks** (FR-STR-10): an automated test that an `sq` block renders its result and updates after a source note changes.
6. **Owner comparison:** **after** section 3's day-7 checks are recorded, the owner takes a clone of the vault and runs each mapped query in Serat (gate head) and the original in Obsidian, both on that clone, and compares the rows. The original comes from the private export; the SQ is the committed text with the map applied backwards, which the script of section 1.1 does locally, and a query that reads `this` is run from the note the map records. The owner reports, per number, "same" or "different" with the kind of difference, without names or rows. A difference is reproduced on a synthetic fixture and reopens the entry. Obsidian stays closed on the real vault, so the day-7 `.obsidian/` check is untouched. This scheduled comparison is not a logged reach. The mapping was not checked against a running Dataview (conformance.md §5), so this is its first check.

**Rollups and task queries are P2** (owner, 2026-12-31, #362): FR-STR-12, FR-LNS-06 and the part of FR-LNS-05 they read, as Must, as the PRD's open question recommended. PRD v1.23 records that this part is the whole FR-LNS-05 row. So the gate claims them (section 4, item 8), and a corpus query that needs them is mapped or a gap like any other. The named cases below are in `grammar/conformance.md` and run with item 2. TC-194 and TC-195 are tests of their own in `bench/sq-conformance/tests/acceptance.rs` (#368): `cargo test -p sq-conformance` runs them, and the table of item 2 does not count them. All pass only if the gate-head run says so.

| Criterion | Cases that evidence it | Missing |
|---|---|---|
| FR-STR-12, US-15: a sum over a project's five linked task notes equals the five estimates | TC-194 (five linked task notes); `rollup-fields` (sum and count over linked notes), `rollup-in`, `rollup-in-where`, `rollup-after-limit`, `rollup-empty`, `rollup-kind-from-filter`, `rollup-count-undeclared`; refused: `two-hops`, `kind-sum-text`, `rollup-sum-undeclared` | Nothing |
| FR-LNS-06, US-28: tasks in 30 notes, an overdue query returns all of them with their source note | TC-195 (30 notes, overdue, each with its source note); `from-tasks-all`, `from-tasks`, `tasks-inherit-due`, `anchor-task` (`task_id` on every row) | Nothing |
| FR-LNS-05: status, text, due, owner and estimate reach a query | TC-195 (all five attributes); `from-tasks-all` (status, text, due, owner), `from-tasks` (estimate), `task-done` (done, marker), `task-due-only-dates`, `task-attribute-present`, `note-field-not-from-task` | Nothing at query level. The parser and index tests are not assessed here |

US-28's criterion that a task can be ticked on a board is P3 (FR-VIW-02, FR-VIW-10). This gate does not claim it, and task rows are read-only in P2.

### 2.2 Clause 2: the hostile cell edit (FR-VIW-05..08, FR-EDT-08, FR-VLT-06, NFR-MNT-03, ADR-0008 Amendment 1)

All of these run in `ci.yml` on ubuntu-latest and windows-latest (plan §6.2), and are gate-eligible like any test. A flake is a defect (NFR-PRF-08). The Rust cases run in the `cargo test` legs. The front-end undo cases of TC-033 are vitest, run by the `vitest` job of `ci.yml` (task #247: **in CI, first run pending**). The ubuntu leg asserts and is in `gate.needs`. The Windows leg is report-only (`continue-on-error`), so a green `definition of done` says nothing about it: the gate reads that leg's own result on the gate head, and it must be green. A local run does not count for TC-033. The job runs the whole suite, so the wall-clock assertion at `app/src/tree/tree.test.ts:484` (under 2000 ms, one sample) now gates on a shared runner; its time from the first hosted run decides whether to loosen it.

| Test | Must show |
|---|---|
| TC-030, property test (NFR-MNT-03, FR-VIW-06) | For every field write over the corpus of real notes, no byte outside the recorded range changes, **and** the target reads back as the value asked for. The corpus holds trailing comments, a space before the colon, empty keys, continuation lines, quoted values, CRLF, mixed endings and BOMs. The case count and seed are recorded |
| TC-032, concurrent external edit (FR-VIW-07) | Refused as `StaleHash` or `RangeMoved` with no byte changed, the view refreshes, and the other program's bytes survive. The window between re-hash and rename that ADR-0016 §2 states is reported as a known limit, not as covered |
| TC-033, undo and redo (FR-EDT-08) | Undo returns the previous bytes exactly and redo reapplies them, with the note open and closed. Other edits since, saved or not, are never lost unasked. **The two-pane arm** (the note open in two panes) applies only if side-by-side panes (FR-EDT-09) ship: PRD v1.24 and ADR-0008 Amendment 2 bind that clause of FR-EDT-08 from then. If panes have not shipped, the gate record states that the clause was not tested. **Open item:** the owner has not confirmed that P2 may close without it (PRD, Open questions). Until they confirm in writing, the arm stays an open item for the gate |
| TC-034, crash mid-write (NFR-REL-01) | A child process killed between temporary write and rename leaves the note at its old or new bytes, never a mix, with at most one spare copy or temporary file |

Also required, from Amendment 1:

- **Pre-write copy** (§7, RISK-001): made before the write with the old bytes; a copy that cannot be made refuses the write.
- **Refusals** (FR-VIW-05): a repeated key, list (flow or block), block scalar, multi-line scalar or a value with a line break changes no byte.
- **Write echo** (§6, FR-VLT-06): every assertion in §6's list.
- **Field creation** (§4, FR-VIW-08): the placement rules, for declared scalar fields only. An undeclared key is not created.
- **The narrowing for views** (#245, branch `task/p2-245-adr-amendments`): its four named tests, from `a_list_cell_is_not_editable` to `a_key_repeated_only_on_a_task_line_stays_editable`.
- **The two parser defects** of §2 (trailing comment inside the range, space before the colon) are fixed, each with a test.

Each of TC-030 and TC-032 to TC-034 has been **seen to fail** with its guard removed (test-plan.md, guard rule). The report records the mutation and the red result. A hostile test that nobody has seen fail is not evidence.

### 2.3 Clause 3: a phrase inside a PDF (FR-NAV-08, FR-BIN-05..10, FR-BIN-19, NFR-SEC-03, NFR-REL-03)

**Demonstration.** On the owner's vault, the owner names a phrase present only inside one PDF. It is typed in the note search box, returns that PDF with a snippet and page locator, and opens at that page. The report records the date, platform, gate head and locator. It quotes the phrase only if the owner agrees.

**Tests on the gate head**, per format in D6's order:

| Order | Format | Needed for |
|---|---|---|
| 1 | PDF | this clause; all rows below |
| 2 to 7 | CSV, DOCX, XLSX, PPTX, EPUB, EML | FR-BIN-05 and FR-NAV-08 (Musts) |

- **Each format:** a known phrase is found by search with the right locator kind (FR-BIN-05, FR-BIN-06), and malformed inputs fail that file alone (NFR-REL-03). A format not reached by M4 needs a written owner scope ruling (ADR-0024 §7); without one it is NO-GO, and with one it is listed as not shipped.
- **Hostile corpus:** truncated files, zip bombs, a looping PDF, a 900-page file, a file over the size limit. Limits kill the child, and no crash reaches the app (FR-BIN-07).
- **Sandbox** (NFR-SEC-03): on each platform where a worker ships, a child that tries to open a socket and to exceed the memory limit is refused both (#244). `link_only` is not accepted (ADR-0024 §5). The platform of the demonstration must be one of those.
- **Cache** (FR-BIN-08): the index is deleted and rebuilt with no re-extraction.
- **Never blocks** (FR-BIN-09): the asset row appears before extraction ends, and NFR-PRF-02 holds while a 900-page PDF is extracted.
- **No extractor** (FR-BIN-10): the file is still a typed asset row, linkable and queryable.
- **Binaries unchanged** (FR-BIN-19): content hashes before and after the full session match, and code-reviewer records that no write path takes a vault path to a binary.
- **No route presents a non-Markdown file as editable** (FR-BIN-19, verified by inspection and test from PRD v1.24): `app/src/AppNonNoteRoutes.test.ts` *(planned: arrives with #371)* passes on the gate head.

### 2.4 Budgets (NFR-PRF-05, NFR-PRF-09; C-06, ADR-0019)

The report uses ADR-0019 §8's two columns and never merges them.

| Budget | Measured | CI-asserted | Gate figure |
|---|---|---|---|
| NFR-PRF-05: 500 rows over 20,000 notes, under 100 ms p95 (TC-036) | Every query shape in the suite over the benchmark vault; the worst shape gates | Job green on the gate head on a gate-eligible runner (ubuntu-latest), runner named | Determinate, gate-eligible `--profile reference` run on RM-1, scanner on |
| NFR-PRF-09: extraction throughput (TC-035) | Per format, MiB/s and pages/s, empty and full cache as separate arms (ADR-0024 §4). Never counted against NFR-PRF-04 | As above | As above |

- **FR-STR-05's range scan** (TC-036-RANGE, `bench/budget/tests/range_scan.rs`, job `prf05-range-scan` on ubuntu-latest and windows-latest, both asserting) is one sub-case of the NFR-PRF-05 row. A green cell for it does not fill that row.
- **A budget is enforced for the gate only with its RM-1 gate figure.** A Linux or report-only result does not substitute. With no gate figure the row reads "owed" and the gate is not GO.
- **ubuntu-latest asserts.** Any Windows job for either budget starts `Always`, and is classed `WhenGateEligible` only once ADR-0019 §2's three conditions are recorded from its runs. Plan §4 F.4 (and task #242's wording) give it a report-only Windows job from the start; plan F.4 to be corrected.
- **A row that is red for a breach already on `main` runs outside `gate.needs` until its owning task lands** (ADR-0019 amendment 2026-12-25). It is never report-only: it asserts in a second job, `prf05-query-shapes-owed`, which stays red while a row misses. Every other asserted row of the budget is in the gated job. **No row is owed today**, so the job is not in `budgets.yml`; a row that qualifies brings it back. An owed row needs a median over the limit in two recorded sittings, one of them hosted or determinate, a live owning task, and a PR that changes no product code. The owning task's PR moves it back. The gate report lists each owed row with its figures. A row that was once green is never listed: ADR-0013 judges the change that broke it.
- **Reported rows** (PRD v1.20, #298): TC-036-ROLL-SUM, -TASKS and -FILTER, that is `folder:"notes"` sorted by `rollup(out.est, sum)`, by `rollup(out.tasks[status != "done"].est, sum)` and by `rollup(out[type = "meeting"], count)`. Each runs in the gated job and prints p50, p95 and the estimate, never asserts and never blocks GO. The same query without the rollup let and its sort key is asserted at 100 ms. They are reported only while the estimate, which prices a folder or link source by its real row count (#301), is above the warn tier, and asserted otherwise. `range-sum-rollup-meetings` and `range-sum-rollup-inbox` (a sorted sum rollup over about 1,800 and 2,800 notes) are under the tier, so bound: ADR-0022 Amendment 3 rules that they are asserted, and #332 does it, after a hosted run. Until then the job only prints them, and they count as misses: the gate is NO-GO. The same holds for the near-tier row (a source priced at 180,000 to 200,000) that is added after #333.
- **The phase gate is NO-GO while any row is owed.**

  | Row (NFR-PRF-05), #297 | p50 / p95 ms, #242 review | p50 / p95 ms, #297 probe | p50 / p95 ms after #297 PR 1: #242; review | p50 / p95 ms after #297 PR 2, #242 | Hosted ubuntu-latest | Hosted windows-latest |
  |---|---|---|---|---|---|---|
  | `folder:"notes"`, sort by `rollup(out, count)` | 192 / 304 | 174 / 224 | 139 / 194; 128 / 144 | 56 / 80 | owed | owed |
  | `folder:"notes"`, sort by `rollup(in, count)` | not run | 292 / 352 | 82 / 113; 82 / 95 | 20 / 27 | owed | owed |
  | `type:project`, sort by `rollup(in, count)` | 168 / 208 | 159 / 214 | 47 / 53; 40 / 41 | 9 / 10 | owed | owed |
  | `from notes`, fields shown, `sort due` | 137 / 163 | 112 / 138 | 74 / 91; 65 / 78 | 53 / 61 | owed | owed |
  | open tasks, `sort note.status` | 103 / 152 | 103 / 161 | 81 / 118; 71 / 106 | 73 / 84 | owed | owed |

  All five are gated rows of `prf05-query-shapes`. The local sittings were on a shared container, the first two at load of about 12 to 15 and the later ones at about 5 to 8; none is a gate figure. ADR-0022 Amendment 2 is done only when these rows pass on ubuntu-latest and windows-latest: **the two hosted figures of each are still to be taken.** A row that misses there returns to the architect with its figures. The `tag` shape's median is within the limit, so it stays gated.
- **NFR-PRF-09 has no threshold yet.** The first runs propose one, and product-analyst records it in the PRD before the gate run. A budget without a limit cannot pass.
- **The other budgets stay binding:** NFR-PRF-01, 02, 03, 04, 06 and FR-VLT-04 are read again on the gate head by the same two columns. The RM-1 figure is required for each (for NFR-PRF-02, the WebView2 run). A green CI cell is required only where a job asserts the limit: NFR-PRF-01's Serat term has none (ADR-0019 amendment 2026-11-25) and NFR-PRF-02 is report-only, and their cells read so. NFR-PRF-07 is P4 and is not read. NFR-PRF-02's scenarios include a note with an `sq` block and a table.
- Reports carry the `tree_digest_sha256`, `VAULT_FORMAT_VERSION`, `INDEX_VERSION` and environment stamp.
- **Watch: `group-by-two-keys`** (`p2-query`, NFR-PRF-05). Bound, asserting in the gated job, and not owed: no breach is recorded (median 70 to 78 ms). Its p95 read 96 to 110 ms at load 8 to 14 on a shared container, and the run failed on it more than once. At load 6 to 7, after #297 PR 1, it read 60 / 68 ms. Not a gate figure.

### 2.5 Theming AA matrix (NFR-USE-03, US-38)

Not a clause of the charter gate. It is P2 scope, so the phase exit rule of `test-plan.md` covers it.

- The contrast test covers every pair in `docs/03-design/ui/theme-matrix.md` (text at 4.5:1, components and marks at 3:1) in the light block and in **each** dark block, reading the installed `tokens.css`. Exempt pairs are listed as exempt, never counted as passes. Today `app/src/styles/contrast.test.ts` covers a subset of the light pairs; extending it is theming study task 3.
- The `vitest` job of 2.2 (#247, in CI, first run pending) asserts the pairs `contrast.test.ts` covers; the full matrix awaits theming task 3. The gate needs it green on the gate head.
- **Demo:** in system mode, changing the OS theme changes the app without a restart.
- NFR-USE-02 itself is P5 and is not claimed.

### 2.6 Values Serat cannot read (FR-STR-01, US-09)

Not a clause of the charter gate. FR-STR-01 is a P2 Must, so section 4, item 8 covers it. **All three cases are drafted and none has been run end to end.** On `main` since `INDEX_VERSION` 20 (874a1ca): the parser reports refused values and stores what the rulings say (`crates/serat-parse/tests/refused_values.rs`), the index keeps and reports them (`crates/serat-app/tests/refused_properties.rs`), and search finds their words (#380, `crates/serat-app/tests/property_search.rs`). Not built: the warning on the open note, which TC-205 needs. Fixtures are synthetic. The rulings are in architecture §4.5 (#380) and its open-questions table (#379).

The forms and their outcomes (architecture, open-questions table, as of `68bebf5`, with the two forms below a key and below a `-` ruled later on 2026-12-31):

| Form | Outcome |
|---|---|
| a map below a key; a list with a map item | `nested`, no field |
| `- - a` or `- [a]` as a list item | `nested`, no field |
| a list with an unquoted `[[Link]]` item | `unquoted_link`, no field |
| `due: "open` with nothing below; a list with an item whose quote never closes | `quote`, no field |
| `key: \|` or `>` with lines below | `block_text`, no field |
| a value read only in part (a plain value continued on the next line, a quoted one that closes later, a flow list left open) or starting on the line below its key | `continued`, no field (a map below is `nested`; a block list is read) |
| `k:`, then `&x one`, `*x` or `!t one` on the line below | `syntax`, no field |
| a list item `-`, then `[[A]]` on the line below | `continued`, no field; not `unquoted_link` |
| `p: {a: b}`, `p: &x one`, `p: *x`, `p: !t one` as the value | read as text: a field, **no** unreadable warning |
| the same four as list items | refused: `nested` for the map, `syntax` for the others |
| a quoted key (`"due": 2026-01-01`), if P2 does not read it | `syntax`, under its plain name |
| `due:2026-01-01` (no space after the colon) | `syntax`, reported, no field |
| `type` or `title` itself read in part | no type, or no title, anywhere |

A refused list holds one readable item too, since one bad item loses the whole list. A key with a space, a dot, a slash or another character no type can declare is not reported; its words are still found (TC-206).

| Test | Must show |
|---|---|
| TC-205, reported as unreadable | A type note declares the fields, one required and one optional. For a note of that type with each reported form above under each of them, opening the note warns that the field cannot be read, names it, gives that reason, and does **not** say it is missing or give any other warning for that value; the warning is shown on the open note. A key reported this way has no frontmatter field, not even the part on its first line. A `type` read in part gives the note no type: `[type:x]` does not return it, and opening it shows one unreadable warning for `type` rather than nothing. A `title` read in part is not used; the first heading or the file name stands in. The forms read as text give their field and no unreadable warning, and a declared date or number still says that the value does not fit. Controls: an absent required field still reads "missing"; a readable value gives no warning; after the value is corrected and saved the warning goes; the same warnings after the index is rebuilt |
| TC-206, found by search, readable or not (from P2, besides the body text) | A word of a readable value returns its note: a scalar (`due: soon`), a list item, a quoted and a number value. So does a word of each form above, in a note of a declared type **and** in a note with no type: the bad item and the readable item of a list, a word two levels down in a map, a word on the continued line, and a word of a `# budget` line inside a block text (it is text, not a comment). A note has **one** row for its properties however many of its values match (body blocks that match have rows of their own); the row says "Properties" and opening it goes to the first line of the properties, also after the note has changed since it was indexed. For a sidecar the row is the asset's. Controls: a word that is nowhere returns nothing; a word that stands only in a key the reader accepts, or in a YAML comment, returns nothing; after the value is removed the word finds nothing; the same results after the index is rebuilt |
| TC-207, text inside a value is not a key | A note with `desc: \|` and `type: project` indented below it has **no** type: `[type:project]` does not return it, and no warning of that type appears on it. A note with `note: one` and `status: done` indented below it has **no** `status` field: `[status:done]` does not return it, and a query does not see it. Both also after the index is rebuilt. `due: "one` with `status: done"` indented below creates no `status` (before version 20 it was `done"`). `tags: [a,` with `type: project, b]` indented below sets no type (before version 20 it was `project, b]`). A `type` or a `title` that is itself read in part (`type: project` with an indented `more`) gives no type and no title. Control: the same lines without the indent do set the type and the field. It failed before `INDEX_VERSION` 20: seen in the parser at `fdcfc6c` for each case above |

Each is seen to fail with its part of the code removed (test-plan.md, guard rule). None of these cases asks that a refused form becomes a queryable field: which P2 must read is the owner's question (PRD v1.26, Open questions). If a form is read, it moves from TC-205 to a case that asks for its field.

## 3. The week-in-vault half

Plan §8 D1 sets the order:

1. **The P1 week runs first** under `p1-gate-protocol.md`. The owner has decided that it will be run, not waived; there is no start date yet (2026-12-31, #362). Implementation of cell editing keeps waiting until that week has finished (D1). Other work on the editor and on how Serat saves may go ahead before the week, and the query blocks already merged (#288, #291) are covered too (owner, 2026-12-31; `docs/01-planning/status-p2-structure.md`, item 15). The week therefore measures the build it runs on, and no longer P1 as merged: the P1 report names that build's commit and the editor and save changes in it that are not P1. The P2 report states the P1 week's dates, the P1 verdict, when the implementation of cell editing started and its first merge commit. Cell editing that started or merged before the week ended is a breach of D1, and P2 is NO-GO until the owner rules on it in writing. If the change was in the build the P1 week ran, the ruling has to say whether that week is run again.
2. **A P2 week** (plan §6.5) runs on a build of the gate head, on the real vault. It is 7 consecutive days and uses the P1 protocol's day-0 and day-7 NFR-CMP-01 procedure, log format and git checks. The log is `docs/05-testing/reports/p2-gate-log.md` *(planned)*.
3. **During the week the owner:** runs the mapped queries in Serat, edits cells from a table on real notes including one undo, performs the PDF demonstration, and keeps type notes, inline fields and `sq` fences in use. The comparison with Dataview waits until after day 7 (2.1 item 6). Where FR-VLT-12 has not passed its tests, the vault stays local (RISK-015).
4. **Day 7:** Obsidian reopens the vault with no configuration loss; type notes and inline fields read as plain Markdown and `sq` fences render as code (NFR-CMP-01, NFR-CMP-02).
5. **After each day of cell edits** the owner checks the diff of the notes edited (git, or against `.serat/prewrite/`). A change outside the edited field is a defect.

A reach for Obsidian or another tool is logged with its reason, as in P1. Reaching for Obsidian in the P2 week fails it only when the reason is not trusting Serat with a note (owner, 2026-12-31, open question 3). Such a reach is logged as "defect (trust)", as in P1; a check of a note for corruption or loss is one.

## 4. GO / NO-GO

**GO** requires all of these on one gate head:

1. No unclassified corpus entry; zero gaps, or every gap accepted by the owner in writing; the Dataview comparison (2.1 item 6) done with no open difference.
2. The conformance suite and corpus cases pass.
3. TC-030 and TC-032 to TC-034 and the Amendment 1 items green on Linux and Windows, each hostile test seen to fail. TC-033's two-pane arm is as its row in 2.2 states: if panes have not shipped, it is an open item until the owner confirms in writing.
4. The PDF demonstration witnessed, and 2.3's tests green for every shipped format.
5. For every budget in 2.4, a determinate, gate-eligible RM-1 figure within limit, and CI green where a job asserts that limit. No owed row is left (2.4). A reported row never blocks.
6. The theme matrix test green.
7. A completed P2 week with no NO-GO event, and day 7 passed.
8. Every P2 requirement has a passing test or recorded inspection citing it. A Should or Could not shipped is listed with the owner's ruling (test-plan.md exit criteria). The owner has ruled that these Shoulds may slip from P2 (2026-12-31, #362): FR-NAV-03, FR-EDT-04, FR-EDT-06, FR-NAV-05, FR-EDT-09, FR-LNS-08, FR-BIN-13, FR-BIN-14 and FR-BIN-20. Each one not shipped is still listed in the report. The ruling covers no other ID: any other Should or Could not shipped (FR-PLT-05 and FR-LNS-09 among them) needs its own.
9. The P1 week has been run (owner, 2026-12-31: it will be run, not waived), and the P1 gate report carries a GO or the owner rules in writing to carry P1 as a risk into P2's close. Any D1 breach is ruled.
10. Open questions 1 and 3 (section 6) are answered. Both were answered on 2026-12-31.

**NO-GO events in the week:** lost or corrupted content; a byte changed outside an edited field; a binary modified; an NFR-CMP-01 failure; a "defect (trust)" reach. The cause is fixed and a new 7-day count starts. The report keeps every attempt.

There is no conditional GO. The only exceptions are written owner rulings: accepted gaps (clause 1), a scope ruling for an extractor format not shipped (2.3), a Should or Could not shipped (item 8), the P1 and D1 rulings (item 9), and, if panes have not shipped, the confirmation that P2 may close without TC-033's two-pane arm (item 3). Every failure becomes a task for the owning dev, with reproduction steps, the vault state and the exact command.

**Who signs.**

| Role | Signs |
|---|---|
| test-engineer | Compiles `docs/05-testing/reports/p2-gate-report.md` *(planned)* from this protocol and states a recommended verdict |
| code-reviewer | No BLOCKING finding open; the Inspect items (FR-STR-09, FR-BIN-19; FR-BIN-19 also needs its test, §2.3) |
| owner | Gap acceptances, scope rulings, the PDF demonstration, the week, **and the verdict** |
| lead | Records the verdict in the status file and charter |

The P2 budget numbers and every re-baseline input go to product-analyst and architect by name in the report.

## 5. Traceability

"Not opened" means the plan names the work (§4 workstream item) and no task number exists yet.

| Clause | IDs | Artefact | Task |
|---|---|---|---|
| Corpus and gaps | FR-STR-06, US-11, ADR-0022 | copies in `bench/compat/dataview/` *(planned)*, original private (§1.1); `grammar/conformance.md` §5 | #233, #237; export owed (D2) |
| Rollups and task queries | FR-STR-12, FR-LNS-05, FR-LNS-06, US-15, US-28 (part) | `bench/sq-conformance`, cases of §2.1; TC-194, TC-195 (`tests/acceptance.rs`) | #278; #362 (scope); #368 |
| Conformance, one statement, types | FR-STR-06..08, US-11, US-12, ADR-0010 | `bench/sq-conformance` | #278; serat-sq #267; corpus #237 |
| Type registry and fields under queries | FR-STR-07 | ADR-0021 and its Amendment 1 (#245); TC-031, `bench/budget/tests/registry_reload.rs`, `bench/budget/tests/coercion_table.rs` | #232, #240, #266 |
| Unreadable frontmatter values | FR-STR-01, US-09 | TC-205, TC-206, TC-207 (§2.6), drafted | #379, #380 |
| No code execution | FR-STR-09, C-03 | review record | not opened (B.2) |
| Embedded blocks, table view | FR-STR-10, US-13 | block widget and tests | not opened (B.4, B.5, C.4) |
| Patch property test | NFR-MNT-03, FR-VIW-06, C-04, US-14 | TC-030; ADR-0008 Amendment 1, narrowed for views by #245 (`task/p2-245-adr-amendments`) | #234; C.2 not opened |
| Stale guard, concurrent edit | FR-VIW-07 | TC-032 | C.5 not opened |
| Undo and redo | FR-EDT-08 | TC-033; `vitest` job in `ci.yml` (in CI, first run pending) | C.4, C.5 not opened; vitest job #247 |
| Crash mid-write | NFR-REL-01 | TC-034 | C.5 not opened |
| Cell shapes, field creation, echo | FR-VIW-05, FR-VIW-08, FR-VLT-06 | ADR-0008 Amendment 1 §2, §4, §6 | #236; C.2 not opened |
| PDF phrase from search | FR-NAV-08, FR-BIN-05, FR-BIN-06 | demonstration; extractor tests | #235; D.2, D.3 not opened |
| Isolation, limits, sandbox | FR-BIN-07, NFR-SEC-03, NFR-REL-03 | hostile corpus; sandbox spike | #244 (on the shared list, not yet in `tasks-p2-structure.md`); D.4 not opened |
| Cache, queue, absent extractor, read-only | FR-BIN-08..10, FR-BIN-19 | ADR-0024 §2, §4, §6 | #235; D.2 not opened |
| Query latency budget | NFR-PRF-05, C-06, ADR-0019 | TC-036; `.github/workflows/budgets.yml` | #242 |
| Extraction budget | NFR-PRF-09 | TC-035 | #242 |
| Theme matrix | NFR-USE-03, US-38 | `docs/03-design/ui/theme-matrix.md`; contrast test | #239; theming task 3 not opened |
| Compatibility and the week | NFR-CMP-01, NFR-CMP-02 | `p2-gate-log.md` *(planned)*; this §3 | gate report not opened |

## 6. Open questions

Questions 1 and 3 had to be answered before GO (section 4, item 10). Both are closed. The numbers are kept as first issued.

1. **Closed 2026-12-31 (owner, #362): yes.** Are inline DQL expressions (`= this.x`) part of the population? They are included in the export. D3 excludes only the JavaScript forms. What this means for the gate is in section 1.
3. **Closed 2026-12-31 (owner, #362): no, as this protocol says.** Should a reach for Obsidian during the P2 week that is not about trust fail the gate? It fails only when the reason is not trusting Serat with a note (section 3).

**CI state of vitest (#247):** in CI, first run pending. Neither the theme matrix nor the front-end undo cases count as asserted until a hosted run is green; the Windows leg does not gate merges (it must still be green at the P2 gate, section 2.2).
