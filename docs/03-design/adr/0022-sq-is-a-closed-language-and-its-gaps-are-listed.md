# ADR-0022: SQ is a closed language, and its gaps are listed

**Status:** proposed (task #233; to be reviewed by rust-core-dev, vue-frontend-dev and test-engineer before `serat-sq` starts) · **Date:** 2026-12-25 · **Serves:** FR-STR-06, FR-STR-07, FR-STR-08, FR-STR-09, FR-STR-12, NFR-PRF-05, US-11, US-12, US-15
**Honours:** C-01, C-03, ADR-0003 (field pivot), ADR-0010 (one statement), ADR-0021 (types and the governing row)
**Source:** P2 plan workstream B.1 (`docs/01-planning/plan-p2-structure.md` §4). The files are `grammar/sq.ebnf`, `grammar/lowering.md` and `grammar/conformance.md`.

## Context

Users write queries into their notes, so SQ is a file format: changing what a query means later changes results in vaults Serat does not control. ADR-0010 fixes how a query runs, but not what the language says about missing values, undeclared fields or unsupported Dataview constructs. Most of a real vault is untyped, and the P2 gate is measured on queries written for Dataview, which guesses kinds at run time.

## Options considered

**Missing values**

1. **Every condition is true or false; a missing value makes a comparison false and `!=` true.** Chosen.
2. SQL's three-valued logic. Rejected: `not (due < today())` would silently drop undated notes.
3. Dataview's order, where null sorts before everything. Rejected: `due < today()` would match every undated note.

**Undeclared fields on an untyped source**

1. **Allow them, with a warning, and let the literal or a selector choose the stored column.** Chosen.
2. Refuse them. Rejected: queries over folders and tags, most of a Dataview vault, would not run.
3. Convert at run time. Rejected: it cannot use the typed indexes, and "high" quietly becoming 0 or missing is what design goal 3 forbids.

**What Dataview has and SQ does not**

1. **Refuse it with an error at the token, and keep a named list of gaps.** Chosen. The corpus (#237) shows which ones the owner's vault uses. **The gate passes with zero gaps there, or with each remaining gap accepted by the owner in writing with its reason** (P2 plan §6); neither this ADR nor the design role can accept one.
2. Add every construct now. Rejected: it enlarges a permanent surface on a guess.
3. Accept and approximate. Rejected: plausible wrong rows.

**Rollups**

1. **A rollup is a let definition, one hop, with an optional filter.** Chosen.
2. A rollup anywhere in an expression. Rejected: it could nest, and it could be evaluated before the plain conditions have removed rows.

## Decision

1. The clauses, functions, attributes and aggregates of `sq.ebnf` are the whole language. Adding a function is an ordinary change with a conformance case. Adding a clause, a second hop, or anything that takes user code needs an ADR.
2. Conditions are two-valued. Missing values sort last in both directions.
3. An unknown field is an error on a typed source and a warning on an untyped one. No value is converted by a query.
4. A scalar key that repeats in a note contributes its governing row only (ADR-0021), and the cell reports how many there are. A field on a task line is not the note's and is never counted or read as one (update below).
5. Nothing the user typed enters the SQL text. The current date is a parameter, in local time.
6. `limit` is added to the clauses FR-STR-06 lists, because Dataview queries use it and it bounds the result. FR-STR-06 must list it; that is product-analyst's change, in #236.
7. Every query is compiled whole, including rollups and `from tasks`, whose requirements (FR-STR-12, FR-LNS-06) are P3. Leaving them out of the grammar would mean widening it after queries exist, which is what ADR-0010's *Tested against* warns about.

   *Note (2026-12-31, task #362): the decision stands, and the phase in its reason is out of date. The owner decided that rollups and task queries belong in P2. FR-STR-12 and FR-LNS-06, and FR-LNS-05 whose task rows they read, are P2 Must from PRD v1.23. Ticking a task from a result stays P3 (FR-VIW-10).*

## Consequences

Positive: a query means the same thing in every vault and on every machine; an unsupported query fails visibly; `serat-sq` needs no database.

Negative:

- Some Dataview queries have no translation. The gaps likeliest to matter at the gate are `flatten`, `file-mtime`, `file-day` and `inline-position`. The last is not a language gap: it depends on what #236 rules for FR-STR-04.
- A Dataview query with `<` on a sometimes-missing field returns different rows in SQ.
- Case is ignored for ASCII letters only, because no function may be registered in SQLite.
- A query on an untyped source depends on the whole registry, so the stale check of ADR-0021 decision 5 must also compare the kinds of the fields it looked up.

Risk: a rollup over the whole vault is legal and slow (*Tested against*). The plan shows it before it runs, and **the interim default is to warn, not refuse**. Product-analyst rules on that in #236, by milestone M2. A rollup that is only shown is computed after the limit, which removes the commonest form of the problem.

## Objections recorded

None yet. No teammate was consulted while this was written; it is proposed on that basis. Questions for the reviewers:

- **rust-core-dev:** may the executor resolve `[[links]]` and compare the registry in the same read snapshot as the statement? Does the bundled SQLite accept the `'floor'` date modifier (3.46 or later)?
- **vue-frontend-dev:** are the four columns per editable cell enough for the table view, including the "2 values" state?
- **test-engineer:** can the runner build the fixture through serat-index, so that the expected rows test the real rows and not the prototype's?

## Tested against

- **Every case in `conformance.md`, by a throwaway Python prototype** that compiled each query and ran it on SQLite 3.55.0 with the repository's DDL at version 13. Writing it changed the design: repeated keys and sidecar notes each returned wrong rows in the obvious lowering, and nested `ends_with` calls made the SQL grow exponentially, hence the size limit.
- **Cost, indicative only.** On a synthetic 20,000-note index the ordinary shapes ran in under 100 ms at p95. A rollup over all 20,000 notes that is sorted on took about 0.7 s, against NFR-PRF-05's 100 ms; the same rollup only shown took about 30 ms. TC-036 decides on the benchmark vault.
- **Not tested: a real Dataview query.** The mapping table is from knowledge of the language. The owner's corpus (D2, #237) is the case that would test this decision, and test-engineer should bring the first query that maps badly back here.

## Update (2026-12-25, task #245): what PRD v1.16 and ADR-0021 Amendment 1 settle

No decision changes. **Serves:** FR-STR-04, FR-STR-05, FR-VIW-05, FR-VIW-08.

- **Task-line fields.** Every read of a note's own fields carries `on_task = 0`: the pivot, the repeated-key count, `has`, list cells and the `tags` field. So `note.due` is never a task's `due`. `coalesce(due, note.due)` stays the mapping for Dataview's inherited page fields. Conformance cases pin both.
- **`inline-position` is narrower.** The bracketed forms are fields once #240 ships. The gap is now bare `key:: value` in mid-sentence.
- **Decision 6 is done:** FR-STR-06 lists `limit`.
- **Costly queries still warn and run.** Product-analyst decides on a threshold, and on refusal, by milestone M2.
- **Editable cells.** The PRD adopts lowering.md §6: lists and repeated keys are read-only, and only declared fields are created. ADR-0008 is narrowed to match.
- **The stale check has a second refusal**, for a type whose rows are still being re-coerced (ADR-0021 Amendment 1 §4).

## Update (2026-12-25, task #273): gaps found by implementing `serat-sq` (#267)

No decision changes. **Serves:** FR-STR-06..10. Where the grammar was silent, the implementation refused, and these rulings keep that: a refusal can be lifted later without changing any query that runs, and an invented meaning cannot be withdrawn. No corpus query argues otherwise yet; #237 may. Each ruling has cases in `conformance.md`.

- **`group by` without `select` is `not-grouped`.** Returning the keys would be a second default projection (lowering.md §5).
- **A rollup's `sum`, `avg`, `min` or `max` over a field with no declared kind is `kind-needed`.** Reading the number column would total only the values that are numbers and not say so (§3). The gap is listed as `rollup-undeclared`.
- **`exists` and the other field functions refuse attributes and lets**, a task's `due`, `owner` and `est` included (§4). A comparison replaces it.
- **A value can be missing; a condition cannot.** A let changes neither (§4, *Missing values*). This qualifies *Options considered*, "a missing value makes a comparison false and `!=` true": that holds when **one** side is missing. When both are, `=` is true and `!=` is false.
- **A missing Bool field is a blank cell**, not a false one, because the note does not say false (§4, *Bool cells*).

## Amendment 1 (2026-12-25, task #281): which query shapes NFR-PRF-05 binds, and what a sort by a rollup costs

**Status:** proposed. It narrows a requirement, so it takes effect when product-analyst puts the wording under *Consequences* below into the PRD (#279). Until then NFR-PRF-05 binds every shape and the rollup sort is recorded as a miss. **Serves:** NFR-PRF-05, FR-STR-08, FR-STR-12, C-06, design goal 4. **Honours:** ADR-0003, ADR-0010, ADR-0019.

**Evidence.** Review of #276: 20k benchmark vault, 500 rows, machine load about 10. Report-only, not gate figures.

| Query | p50 ms | p95 ms | Estimated lookups |
|---|---|---|---|
| Typed filter | 6.5 | 7.0 | not recorded |
| Untyped, all notes, three fields | 79 | 128 | 202,000 |
| All notes, sorted by a rollup | 283 | 369 | 707,000 |

The second misses at p95 because every note is pivoted before the limit; #280 pages first. The third misses at p50, so load does not explain it, and paging cannot help: the sort needs the rollup of every note.

### Decision

*PRD v1.20 replaces condition (a), and the third bullet below, for rollups that read more than links: see the note of task #298 and Amendment 3 decision 1.*

1. **A query is outside the 100 ms only if all three hold.** Every other shape is bound, whatever its sort key.
   - (a) Its plan has both `full_scan` and a rollup with `after_limit = false`.
   - (b) Its estimate is above the warn tier.
   - (c) The same query without its early rollups, that is, without those lets and every condition, key and column that uses them, is itself within the budget. TC-036 measures that remainder and gates it.

   Without (c), adding `where n >= 0` on a rollup `n`, or a rollup that nothing uses beside a `group by`, would take any slow scan out of the budget. The reason for the line in (a): elsewhere the work per row is fixed by the query text, and here it is also multiplied by the links of every note in the vault.
   - `full_scan` is true for all notes and also for a tag, because no index narrows either. A `where` on a field does not change it: the plan cannot say how many rows the condition leaves. The one condition that does is `where not done` on `from tasks`, which has its own index.
   - A rollup that is only shown runs after the limit, so it is bound. So is a sort by a rollup over a type, a folder or a link.
   - The rollup may be needed by `sort`, `where`, `on` or `group by`; the rule is the same.
2. **The warning `expensive` is necessary and never sufficient.** The untyped query above is estimated just over the warn tier and is still bound. If the warning exempted, raising an estimate would turn a red budget green.
3. **An exempt query is reported, never dropped.** TC-036 prints its p50, p95 and estimate beside the gated figure of its remainder. A bound shape that misses is a finding for this ADR, not a candidate for the exemption.
4. **For P2, estimate and warn is the final answer for this shape.** No materialised rollup is added.
5. **The estimate must grow with the number of notes, and it does.** It charges a rollup that runs before the limit once per source row (lowering.md §8). For `from notes let n = rollup(out, count) select title, n sort n desc` that is 35 lookups for each of about 20,200 notes, or 707,000: 3.5 times the warn tier and a seventh of the refuse tier. At 283 ms this is about 0.4 µs a lookup, the same rate as the untyped query, so this shape is not under-estimated. Over a full scan the mean number of links is also exact, because the rows add up to the whole `links` table; a hub note does not hide.

### Options considered for making it fast

1. **A derived table of count and sum per (note, field).** Rejected on cost and reach, not on principle: it would be rebuildable from the files, so C-02 and ADR-0002 allow it.
   - It serves few rollups. A filter such as `out.tasks[status != "done"].est`, the reference query's, cannot be answered from an unfiltered total, and `min`, `max` and `avg` need more than a sum.
   - It is not a per-note write. For `out` rollups, changing a field in one note changes the total of every note that links to it. For the 679-inbound hub of architecture §3.1.1 that is up to 679 more rows per changed key. If those rows lie on different pages, that is up to 679 more WAL frames on a save that already writes about 682, roughly doubling it, on the path NFR-PRF-03 budgets at 50 ms. This is arithmetic from measured counts, not a measurement.
   - Creating, renaming or deleting a note re-resolves links, so those writes would fan out too, and the rebuild (NFR-PRF-04) would have to fill the table.
2. **Link counts only: outgoing and incoming, per note.** Deferred. It serves only an unfiltered `count`, which is the query measured above. A save that changes no link writes nothing; otherwise the cost is the note's own row and one row per link added or removed. The counts must follow the lowering's rules (each neighbour once, never the row itself, an asset through its sidecar).
3. **A cheaper statement: an index on `links` that holds both ends, or one grouped pass over `links` in place of a subquery per note.** Deferred, and to be tried first. It serves every rollup, stays one statement (ADR-0010) and adds no derived state. Its gain is not measured.

Options 2 and 3 may each need an `INDEX_VERSION` bump, which costs a rebuild and nothing else (ADR-0002). **Reopen when** the owner's corpus (#237) has a query of this shape. Try option 3, then 2, with the save benchmark run beside the query benchmark.

### Consequences

**For the PRD (product-analyst, #279).** Suggested wording for NFR-PRF-05:

> A query returning 500 rows over a 20,000-note vault shall complete within 100 ms at p95. This binds every query except one that visits every note or task without an index to narrow it, must compute a rollup for each before it can filter, group, sort or limit, and has an estimated cost above the warning threshold. Such a query is outside the 100 ms, but the same query without that rollup is not. It shall show its estimated cost and the `expensive` warning, shall not block typing, and shall be refused above the refusal threshold. Its measured time is reported beside the budget. The `expensive` warning alone does not exempt a query.

- **A user can still write a query that takes about 0.3 s at 20,000 notes, and longer in a larger vault.** They are told so, and can narrow the source or show the rollup without sorting by it.
- In a sparsely linked vault the same query may not warn, and is then bound: at two links a note the example is estimated at about 160,000, or about 65 ms at the rate above. **This holds only for rollups that do not read tasks.** One over `out.tasks` was under-priced until #282 (done), which charges the linked notes' tasks.
- A scan that sorts or filters on many fields is bound and may miss. At 0.4 µs a lookup, about five such fields fill 100 ms even after #280. ADR-0003 already asks for a many-field query in the benchmark.

**Follow-ups, none done by this amendment:**

- **#280 (rust-core-dev, done):** when fields that are only shown are pivoted after the limit, the plan must count them apart and the estimate charge them for `row_cap` rows. Otherwise the untyped query keeps warning after it is fast.
- **#282, estimate of a rollup over tasks (rust-core-dev, done):** `estimate` never reads `RollupPlan::tasks`, so `out.tasks` is priced as if each linked note had no tasks. Add the mean number of tasks per note, T: `R x (1 + D x (3 + 2 x pivots + T))` when the rollup reads tasks. lowering.md §8 changes with it.
- **Drop unused lets in a grouped query (rust-core-dev, done in #283):** in a folded query every let is computed before the fold, so `from notes let n = rollup(out, count) group by status select status, count()` computes `n` for every note and never reads it. The compiler should emit no let that no clause reaches, directly or through another let, and leave its rollup out of the plan. The let is still typechecked, and the rows do not change. lowering.md §5 pass 5 changes with it.
- **#242 (test-engineer):** TC-036 asserts the worst **bound** shape, remainders included. It classifies by decision 1 from the plan and the estimate, not from a list of queries. `p2-gate-protocol.md` §2.4 still says that the worst shape of all gates. The untyped query stays red until #280.

### Objections recorded

None yet; no teammate was consulted beyond the review evidence above. The review of this amendment (task #281) found that any early rollup exempted a query; decision 1 (b) and (c) answer it. To confirm: rust-core-dev the fan-out arithmetic, test-engineer that decision 1 can be read from the plan and its remainder built, product-analyst the wording.

## Amendment 2 (2026-12-25, task #297): the lowering for rollup-sorted and field-sorted bound shapes

**Status:** accepted 2026-12-25; built by #297. PR 1: decision 1 (`INDEX_VERSION` 18, with a partial index on online-only notes). PR 2: decisions 2 and 3, checked by `lowering_diff.rs` in `bench/budget`, which compares each statement with the one without them. Measured with #242's harness on a loaded container, p95 ms before PR 1 and after PR 2, two sittings each, not gate figures: `folder` by `out` 147/135 to 53/50, `folder` by `in` 207/202 to 37/26, `type:project` by `in` 146/115 to 6/6, `sort due` 87/71 to 57/55, `sort note.status` 81/75 to 78/72: under the limit before and after, so the per-note join gained nothing measurable there. `prf04-full-rebuild` 8.0/8.7 s to 8.3/8.6 s; `prf03-save-to-index` p95 2.4/4.4 ms to 8.2/4.3 ms (the first pair differs in file sync and rename time); a save of the 679-link note p95 22/22 ms to 34/19 ms. **Still owed:** the hosted ubuntu-latest and windows-latest figures that *Done when* requires. **Open, not blocking:** why `sort note.status` did not gain; no cause has been found. **Serves:** NFR-PRF-05, NFR-PRF-03, FR-NAV-04, FR-STR-08, FR-STR-12, C-06. **Honours:** C-02, C-03, ADR-0002, ADR-0003, ADR-0010. Follows Amendment 1's reopened option 3.

### Why these shapes are slow

The links table is not scanned per note: `ix_links_src` and `ix_links_dst` exist and are used. The cost is per link, for every row of the source, before the sort:

- **Row visits.** Neither index holds the other end, so every link costs a visit to its `links` row. For `out` those rows lie together. For `in` they are scattered over 15 MB: the 797 projects have 43,706 inbound links.
- **Joins a count does not need.** Each neighbour is looked up in `notes` (twice for `out`, and again for its sidecar) and joined to `ta`, although a plain count reads none of them.
- **The source is not small.** `folder:"notes"` holds 9,371 of the 20,200 notes, so its index narrows little.
- **Fields.** `from notes ... sort due` joins all three shown fields for every note, though only `due` decides the order. Open tasks sorted by `note.status` make the same join again for each task of a note.

### Decision

1. **`links(dst_note, src_note)` replaces `links(dst_note)`** under the same name, `ix_links_dst`. `INDEX_VERSION` becomes 18, which costs one rebuild (ADR-0002). `ix_links_src` stays as it is.
2. **An unfiltered `count` over `in` or `out` is lowered to a count over `links` alone.** One statement, built-in functions only. The rows are the same because the dropped joins to `notes` could neither remove nor repeat a neighbour. `src_note` and a non-NULL `dst_note` always name an existing note: both are foreign keys, enforced on every connection, and deleting a target sets `dst_note` to NULL. Unresolved links and tags are NULL and are excluded in both forms. A sidecar belongs to one asset, since its path is the asset's path plus `.md`. `rollup(out.f, count)`, any filter and any other aggregate keep the general form.

   ```sql
   -- in: b1 is the row, b2 its asset or NULL
   (SELECT count(DISTINCT l.src_note) FROM links l
     WHERE l.dst_note IN (s.b1, s.b2) AND l.src_note <> s.b1)
   -- out: sd is a first CTE, the assets that have a sidecar
   sd AS MATERIALIZED (SELECT d.id AS asset, sc.id AS sidecar
     FROM notes d JOIN notes sc ON sc.path = d.sidecar_path WHERE d.sidecar_path IS NOT NULL)
   (SELECT count(DISTINCT coalesce((SELECT sd.sidecar FROM sd WHERE sd.asset = l.dst_note), l.dst_note))
      FROM links l WHERE l.src_note = s.b1 AND l.dst_note IS NOT NULL
       AND coalesce((SELECT sd.sidecar FROM sd WHERE sd.asset = l.dst_note), l.dst_note) <> s.b1)
   ```
3. **Only fields that decide the rows are joined before the limit.** This extends #280 from "no deciding field" to "each field by itself": a field read by `where`, `sort`, `on` or a view's `group by`, directly or through a let, is joined early; a field only shown is joined on the page. The early CTE carries the deciding values, the ids and the path, and the rest is read by id afterwards. In `from tasks`, early fields of the note are joined once per note, not once per task.
4. **Every other rollup keeps its lowering.** Sorted on above the warn tier, a value, filtered or task rollup is reported and not asserted (PRD v1.20 and v1.21; the note of #298 at the end). Since #301 a folder or link source is priced by its real row count, so only a query above the tier is exempt. At or below the tier it stays bound, and so does an unfiltered `count` over a type, a folder or a link, whatever its estimate.

### Measured, indicative only

Benchmark vault (20,200 notes, 220,367 links), SQLite 3.55.0 through the Python driver, reader's 2 MB cache, container at load 12 to 15. p50 in ms, range over repeated sittings. The rewritten statements returned the same rows. The counts were also compared over every row of the source with 5,000 paired assets added, linked together with their sidecars and from them.

| Query | Before | After |
|---|---|---|
| `folder:"notes"`, sort by `rollup(out, count)` | 231 | 65 to 85 |
| `folder:"notes"`, sort by `rollup(in, count)` | 316 | 39 to 65 |
| `type:project`, sort by `rollup(in, count)` | 143 | 6 to 10 |
| `from notes`, three fields, `sort due` | 105 to 171 | 57 |
| open tasks, `sort note.status` | 92 to 159 | 67 to 79 |

The `out` count over a folder has the thinnest margin: its slowest runs were 95 to 121 ms at this load. TC-036 on the hosted runners decides. If it misses there, that is a finding for this ADR.

**Write cost.** Setting and re-resolving the 679 inbound links of the hub note wrote 645 WAL frames with today's indexes and 646 with decision 1; the time did not rise. Resolving every link, the rebuild's step, did not slow either (2.1 s and 1.8 s).

### Options considered

1. **Widen `ix_links_src` as well.** Rejected. It takes the `out` count to about 50 ms, but `dst_note` changes when a link is re-resolved, so a hub save would touch that index at every linking note: 1,105 WAL frames instead of 645 and 29 ms instead of 19, against NFR-PRF-03's 50 ms.
2. **In and out counts as columns of `notes`, kept by the writer.** Allowed: they are derivable from the files (C-02) and are not the per-field totals that Amendment 1 rejected. Not chosen. They serve exactly the queries that decision 2 serves, and every save would have to correct the counts of the notes it links to, with the sidecar and repeated-link rules written a second time in the writer. This is the fallback if decision 2 misses.
3. **One grouped pass over the linked notes' values, for the general rollup.** Deferred. It took the slow cases below from about 370 to 670 ms down to 160 to 290, still over the limit, and slowed the filtered count over `in` from 41 to 111 ms. It also adds floating-point values in another order, which changed the last digits of some sums.
4. **A larger reader cache.** Rejected: 16 MB instead of 2 gave no consistent gain.

### What this does not fix

**A rollup with a field, a filter or tasks, sorted on over a large folder, still misses, and no lowering tried here brings it under 100 ms.** Over `folder:"notes"`, with both link indexes widened, which is more than decision 1 gives: `rollup(out.est, sum)` 673 ms p50, `rollup(out.tasks[status != "done"].est, sum)` 369, `rollup(out[type = "meeting"], count)` 147; the same count over `in` took 41. Over `type:project` the task sum took 64. Amendment 1 binds these because a folder has an index, but an index that returns half the vault does not bound the work.

**Ruled by #298, closed with PRD v1.20:** above the warn tier these shapes are estimate-and-warn, reported by TC-036 and not asserted, and their remainders stay asserted. They no longer hold the phase gate. The note of #298 has the conditions. #301 has landed: sources are priced by real row counts, and a query is exempt only above the warn tier. An unfiltered `count` over a type, a folder or a link stays bound.

### Consequences

- **Estimate** (lowering.md §8). A link count costs `R x (1 + D)`. Early and late fields are counted apart: `S x (1 + E) + J x 2P_early + Q x 2P_late`, where J is S, or for `from tasks` the smaller of S and the number of notes. At 20k, `sort due` falls from 202,000 to 123,200 and `sort note.status` from 232,590 to 117,930, both under the warn tier.
- **The exempt query stays exempt:** all notes sorted by a link count is estimated at 262,600, still above 200,000. It is also faster.
- **`folder:` sorted by a link count still warns `expensive`**, at the same 262,600, though it is fast. The warning is pessimistic until S is counted for a folder.
- `schema/001_init.sql`, `grammar/lowering.md` §5 and §8 and architecture §4.4 change in #297's own PRs, each with its code, so that no commit holds a schema that differs from its version.

### Task text for #297 (rust-core-dev)

> **[P2/impl] #297 Lower link counts without joining notes, and join only deciding fields before the limit**
> Serves NFR-PRF-05, NFR-PRF-03, FR-NAV-04, FR-STR-08, FR-STR-12. Honours ADR-0022 Amendment 2, ADR-0010, ADR-0003, ADR-0002, C-03. Blocked by #280 and #242. Two PRs; each moves the TC-036 rows it turns green from the owed list to the gated one (p2-gate-protocol.md §2.4).
>
> **PR 1, the index (serat-index).** `ix_links_dst` becomes `links(dst_note, src_note)`; `user_version` and `INDEX_VERSION` 18, with the version note in `001_init.sql`, and the partial `ix_notes_not_local`. Tests: the index columns, the rebuild from 17, and plan pins that `in` uses `ix_links_dst` as a covering index; R2's plan test unchanged.
>
> **PR 2, the lowering (serat-sq, serat-core, serat-index).** Decisions 2 and 3.
>
> *Link counts.* Lower `rollup(in, count)` and `rollup(out, count)` with no field, filter or tasks as in decision 2; emit `sd` once, and only when an `out` count is used. `RollupPlan` says that a rollup reads links only; `estimate` charges it `R x (1 + D)`. Update lowering.md §5 pass 4 and §8, and architecture §4.4. Tests: conformance cases for a note linked twice, a self-link, a link to an asset with a sidecar, to both the asset and its sidecar, to an asset without one, an unresolved link and a tag; **a differential test** that runs the general form and the link count, for `in` and for `out`, over every row of a generated vault and requires equal counts, with these targets present: an unresolved link (`dst_note` NULL), a target deleted after it was linked (set to NULL), and an online-only note (`local = 0`, which has a row and so counts). Rows: `folder` by `out` and by `in`, `type:project` by `in`.
>
> *Deciding fields.* `Plan` counts early and late pivots in place of `paged_pivot`; `estimate` as under *Consequences*; lowering.md §5 pass 5 and §8. A folded query is unchanged. Tests: the same rows and order as the statement that joins first, for a field that is sorted and shown, one read through a let, a view's `group by`, ties, missing values, and several tasks in one note; provenance columns unchanged. Rows: `from notes ... sort due`, open tasks `sort note.status`.
>
> **Done when** the rows pass on ubuntu-latest and windows-latest, `prf03-save-to-index` and `prf04-full-rebuild` show no regression in a same-session A/B against the commit before PR 1, with the 679-link note in the save set, and `cargo test --workspace` and clippy pass. A row that still misses returns to the architect with its figures; it is not re-listed by the PR that failed to fix it.

### Objections recorded

None yet; no teammate was consulted beyond the review of #242, which found the shapes. To confirm: rust-core-dev the lowering and the WAL figures through the real writer, product-analyst's ruling is in (#298).

## Note (2026-12-25, task #298): value, filtered and task rollup sorts are estimate-and-warn

**Serves:** NFR-PRF-05, FR-STR-06, FR-STR-12, C-06. Product-analyst ruled Amendment 2's open item in PRD v1.20, and this note takes effect when that version is merged. It closes *What this does not fix*. The lowering decisions do not change.

**The ruling.** A rollup that names a field, has a filter or reads tasks, and that must run before the limit, puts its query outside the 100 ms **when the estimate is above the warn tier**, whatever the source. The query runs, shows its estimate and `expensive`, and is reported by TC-036, not asserted.

- **Amendment 1 decision 1 (a) now reads:** the plan has a rollup with `after_limit = false`, and either `full_scan` holds or that rollup reads more than links. Conditions (b) and (c) stand: the estimate must be above the warn tier, and the remainder is still asserted.
- **An unfiltered `count` over a type, a folder or a link stays bound and asserted**, whatever its estimate (#297).

**Precondition, met: #301.** `estimate()` now prices a folder or link source, alone or mixed, by its real row count, as it already did a type (lowering.md §8). So the ruling above decides for every source: a query of this class is exempt only when its estimate is above the warn tier, and a small folder is bound. The interim limit to the three TC-036-ROLL rows has lapsed (PRD v1.21).

With real counts the three rows remain exempt, by lowering.md §8 with D = 11 and T = 4:

| Row, over `folder:"notes"` (9,371 notes) | Lookups per note | Estimate | Crosses the warn tier at |
|---|---|---|---|
| TC-036-ROLL-SUM | 57 | 534,147 | about 3,500 notes |
| TC-036-ROLL-TASKS | 79 | 740,309 | about 2,500 notes |
| TC-036-ROLL-FILTER | 35 | 327,985 | about 5,700 notes |

**Below the tier such a query is bound, and it may miss.** Scaled from the loaded 673 ms, a sum over 3,500 notes would take about 250 ms; no quiet figure exists. #297's PR 2 helps only with fields of the query's own rows that are shown and do not decide the order. It does not change the work inside a rollup, so it is not a full remedy. A measured miss there comes back to this ADR, and the first lever to try is Amendment 2's option 3, the grouped pass.

## Amendment 3 (2026-12-25, task #331): rollups that run before the limit are computed in one grouped pass

**Status:** ruled by the architect. Not on `main`. The grouped pass is built on #332's branch (4c27583) and is held there: it missed acceptance 3 of Amendment 4 on 2026-12-31, and the owner has the choice. `main` computes these rollups in the correlated form. Decision 4, the two prices, is not built (#333). **Serves:** NFR-PRF-05, FR-STR-06, FR-STR-12, C-06, design goal 4. **Honours:** C-02, C-03, ADR-0002, ADR-0003, ADR-0010. It takes up Amendment 2's deferred option 3.

**The gap.** Since #301 a sum rollup sorted over a mid-size folder is estimated under the warn tier, so NFR-PRF-05 binds it, and it misses. The review of #301 read 139 and 183 ms p95 over 1,794 and 2,792 notes (PRD v1.21), and a later run 177 and 187.

### Decision

1. **The condition in force.** PRD v1.20 replaces Amendment 1 decision 1 (a), as the note of #298 words it. PRD v1.21 ends the interim limit to three named rows. A query with such a rollup is exempt only when its estimate is above the warn tier; (b) and (c) stand.
2. **Option 3 is built in P2; the class is not scoped out.** Every rollup that runs before the limit and reads more than links is lowered to the grouped pass below. A rollup that runs after the limit keeps the correlated form, and an unfiltered `count` keeps Amendment 2's. Scoping the class out would exempt a query for being slow when a faster statement exists, which Amendment 1 rules out.
3. **It is still one statement** (ADR-0010, C-03). The pass is three more CTEs in the same `WITH ... SELECT`, with built-in functions only. The query's text alone decides its shape. No index, table or `INDEX_VERSION` changes.
4. **There are two prices** (amended 2026-12-31, tasks #333 and #357; PRD v1.28; #357 is built, #333 is not). The **mean price** is the estimate of today. The **link price** counts the source's links in place of `S x D`, for the same rollups. This is the correction for hub notes. Both are under *The two prices* below.

   | What is decided | By |
   |---|---|
   | The `expensive` warning, and the estimate shown with it | The link price, above 200,000 |
   | Whether NFR-PRF-05's 100 ms binds, in decision 1 | The lower of the two, at or below 200,000 |
   | Whether the query is refused, and the estimate shown then | The mean price, above 5,000,000 |

   **So nothing leaves the budget and nothing that runs today is refused:** the mean price is never above today's estimate. A query with few links can come under the budget, and some queries warn while the 100 ms still binds them. To take a query out of the budget would be the owner's decision. The lead chose this; the first text of this decision let the link price alone move the exemption line.
5. **`from tasks` is priced as every task.** Accepted: the row count is never too low, so a query that keeps few tasks can warn early. The price as a whole is not an upper bound: a rollup in such a query keeps the means D and T, so where the notes with many tasks also have many links it can still be too low and warn late.

### The grouped pass

For `rollup(out.est, sum)`, where `s` is the CTE that the correlated form would read:

```sql
nb AS MATERIALIZED (            -- each (row, neighbour) once; one per direction, shared
  SELECT DISTINCT s.note_id, <linked note, through sd as in Amendment 2> AS other
  FROM s CROSS JOIN links l ON l.src_note = s.note_id WHERE l.dst_note IS NOT NULL),
nv AS MATERIALIZED (            -- each distinct neighbour is read once
  SELECT q.other, f1.val_num AS v
  FROM (SELECT DISTINCT other FROM nb) q <the joins of pass 3 on q.other>
  WHERE <filter> AND f1.val_num IS NOT NULL),
rv AS MATERIALIZED (
  SELECT nb.note_id, total(nv.v ORDER BY nv.other) AS v
  FROM nb CROSS JOIN nv ON nv.other = nb.other
  WHERE nb.other <> nb.note_id GROUP BY nb.note_id)
-- the let: ifnull((SELECT v FROM rv WHERE rv.note_id = s.note_id), 0.0)
```

- **`in`** reads `l.dst_note IN (row, its asset)` and takes `l.src_note`.
- **Tasks** join `tasks` in `nv` on `other`, one row per task, and the aggregate orders by `other`, then the task's id.
- **`notes` is joined in `nv` only if the filter or field reads an attribute of the note**, and the asset only if it reads one of the asset. Foreign keys make every neighbour a note.
- **The order inside `total` and `avg` is required.** It adds the values in the order the correlated form does, which answers Amendment 2's objection about last digits.
- **Over nothing**, `sum` and `count` are 0, and `min`, `max` and `avg` are missing, as now. A neighbour without the value is dropped from `nv`, except under a `count` that names no field.
- **In `from tasks`**, `nb` starts from the distinct notes of the rows.

### Cost model

Let L be the links of the source's notes in the rollup's direction, and U the distinct notes they reach (U is at most L, and at most every note). The correlated form reads each neighbour once per link; the grouped pass reads it once:

| Form | Index lookups |
|---|---|
| Correlated | `S + L x (3 + 2 x pivots + T)` |
| Grouped | `S + L + U x (1 + 2 x pivots + T)`, plus about 2L probes of temporary tables |

**The link price** is `R + L x (3 + 2 x pivots + T)` for these rollups. It is deliberately not lowered to the grouped count: a cheaper price would move the exemption line in the same change that makes the query faster. It is an estimate, not a bound: L is counted or bounded, but T is still a mean, so a rollup over tasks is under-priced when the linked notes hold more tasks than most.

**Counting L** is one more read of a link index in the query's snapshot, before the statement, as #301 counts S. It is made only for such a rollup over a narrowed source, once for each direction, and not at all when the mean price already refuses the query. It took 0.3 to 1.3 ms for the sources of up to 2,792 notes below, and 4.4 ms at most for 9,371. The rows still come from one statement.

**Why the mean is not accepted.** The 797 projects have 43,706 inbound links, 55 each against a mean of 11. `from type:project let n = rollup(in.est, sum) select title, n sort n desc` is estimated at about 46,000 and takes about 240 ms. With L it is about 220,000: it warns, as it should. The 100 ms still binds it, because its mean price is 46,000 (decision 4).

### The two prices

As formulas that a test can compute from the plan and the row counts (`estimate` in `crates/serat-index/src/query.rs` is the first of them today):

    mean price = S x (1 + E) + J x 2P_early + Q x 2P_late
               + for each rollup:  R x (1 + D x (3 + 2p + T)),  or  R x (1 + D) if it reads links only

    link price = the same, but for each rollup that runs before the limit and reads more than links,
                 in a query that is not `from tasks`:  R + L x (3 + 2p + T)

- `E`, `J`, `P_early`, `P_late`, `p`, `D` and `T` are those of lowering.md §8, with tags counted as Amendment 6 now rules. `Q` is the smaller of `S` and the plan's `row_cap`, which is the query's `limit` and never more than 501, one above the 500 shown. `R` is `S` for a rollup before the limit and `Q` for one after.
- **`S` and `L` are counted for one source and bounded for a mixed one.** `S` works like this since #301; `L` follows it, for the rollup's direction:

| Source | `S` | `L` |
|---|---|---|
| `type:`, `folder:`, `backlinks`, `outlinks` | Its notes; for the last two, the links to or from the anchor | The rows of `links` from those notes (`out`, tags and unresolved links included, because the statement reads them too) or to them and their assets (`in`), each note once |
| `and` | The smallest side | The smallest side, which need not be the side that gives `S` |
| `or` | The sum of the sides, at most every note | The sum of the sides, at most every link. A note on two sides counts twice |
| A tag, `not`, `notes`, `assets` | Every note | Every row of `links`, with no count made |

- **A mixed source is therefore priced too high at times,** in both prices. It can then warn early, as today.
- **The counts for `L` together read at most as many entries as `links` has.** A side that this cuts short counts as every link. A source with one side is never cut.
- **For a source with no index the link price is never above the mean price,** because `D` is rounded up.

### Measured, indicative only

A copy of the 20k benchmark index (`INDEX_VERSION` 18), hand-written SQL on SQLite 3.55.0 through the Python driver, 2 MB cache, load about 5, 25 runs (9 for `folder:"notes"`). p50/p95 in ms. Both forms returned the same rows and order, unlimited, in every case. **Not gate figures.** *Filtered sum* is `rollup(out[status != "done"].est, sum)`; *filtered count* is `rollup(in[type = "meeting"], count)`; *open-task sum* is the sum of `tasks[status != "done"].est`, in the direction given.

| Source, direction | L | Rollup | Correlated | Grouped | Estimate with L |
|---|---|---|---|---|---|
| `folder:"meetings"`, `out` | 25,641 | sum | 130/135 | 66/69 | 132,000 |
| | | open-task sum | 79/93 | 63/70 | 183,000 |
| | | filtered sum | 167/178 | 68/72 | 183,000 |
| `folder:"inbox"`, `out` | 30,092 | sum | 152/196 | 74/97 | 156,000 |
| | | filtered sum | 206/217 | 78/82 | 216,000, exempt |
| `type:project`, `in` | 43,706 | sum | 236/260 | 90/101 | 220,000, warns; bound by its mean price |
| | | open-task sum | 161/176 | 119/132 | 308,000, warns; bound by its mean price |
| | | filtered count | 50/58 | 33/44 | 133,000 |
| `folder:"notes"`, `out` | 101,722 | sum | 554/614 | 205/207 | 527,000, exempt |

- **Just under the tier it may still miss.** For sources built to be priced at 199,000 to 200,000, the plain sum read 89 to 106 ms p50 and 96 to 131 p95, against 205 to 242 and 231 to 285 before. The open-task sum read up to 122 p95 and the filtered sum up to 103 (15 runs each). Such a query stays bound.
- **Small sources were tested only with an earlier version of the pass, which still joined `notes`:** ten notes took under 1 ms at the median in both forms. In that version a few task sums over larger sources were about 10 ms slower than the correlated form.
- Amendment 2's slowdown of the filtered count over `in` (41 to 111 ms) did not recur: 86 to 62 ms p50 over `folder:"notes"`, also in that version.

### Budget it must meet

Four rows, all bound, so none may be report-only (ADR-0019 §2). **A miss in any of them blocks the phase GO.**

- **`range-sum-rollup-meetings` and `range-sum-rollup-inbox`** are asserted at 100 ms p95 in `prf05-query-shapes`, on ubuntu-latest and windows-latest. The figures above are a prototype's and the inbox margin is 3 ms, so **#332's branch first records a hosted run of both rows on both runners**, and its PR quotes it. Without that run the PR waits.
- **The near-tier row** is a sum rollup over a source whose **link price** is between 180,000 and 200,000; its mean price does not matter, since the lower of the two is then at or below 200,000. The link price comes with #333, so a PR that changes only the bench adds this row after #333, on the same terms. It may well miss: the prototype read up to 131 ms.
- **The project row** is the project query of *Cost model*, which #333 adds. Its link price is above the tier and it is bound, so it is asserted like the others. In Amendment 4's measurements on #332's branch it read about the same as the inbox row (38 ms p50 here), so expect it close to the limit on hosted windows-latest.
- **The near-tier row is no longer the dearest bound query.** A source of few notes with very many links can have a link price far above 200,000 and a mean price below it. It is bound today too, and no row has shown it. **#333's PR therefore quotes one figure for the dearest such source it finds in the 20k vault.** Over 100 ms is a breach of NFR-PRF-05, and comes back here.

| Hosted result | Status of the row |
|---|---|
| p95 within 100 ms on both runners | Asserted in `prf05-query-shapes` |
| Median over 100 ms | Owed: it asserts, red, in `prf05-query-shapes-owed`, if it meets every condition of ADR-0019's amendment of task #297. That needs a second recorded sitting, a live owning task and a PR that changes no product code, so #332 cannot list its own rows |
| Only p95 over 100 ms | Not owed, by the same amendment. It belongs in the gated job, so the PR that adds the assertion does not merge while it is red |

Every miss comes back here with its figures. Next levers: fewer reads in `nv`, then a lower warn tier, which is a PRD change.

### Options considered

1. **Scope the mid-size class out with its own bound.** Rejected: see decision 2.
2. **Group only above some source size.** Rejected: two lowerings to prove equal, for no measured gain on small sources.
3. **Keep the mean D.** Rejected on the project query above.
4. **Price the grouped form exactly.** Rejected: U is not known without doing the work, and see *Cost model*.

### Task text (rust-core-dev), two PRs in this order

> **[P2/impl] #332 Compute early rollups in one grouped pass.** Serves NFR-PRF-05, FR-STR-12, C-06. Honours ADR-0022 Amendment 3, ADR-0010, C-03. Crate serat-sq; rows in `bench/budget`. Lower as in *The grouped pass*; keep the correlated form in `compile_general` for the differential test. Update lowering.md §5 pass 4, and p2-gate-protocol.md and test-plan.md for the two asserted rows. Tests: `lowering_diff.rs` compares both forms, unlimited and in order, for every aggregate, `in` and `out`, tasks, filters on fields and on attributes, two rollups in one query, a folded query and `from tasks`; with a repeated link, a self-link, an asset with and without a sidecar, an unresolved link, and a row with no neighbours; sums compared bit for bit. **Done when** the hosted run is quoted, both rows are asserted and green under *Budget it must meet*, and no gated row regresses.

> **[P2/impl] #333 Price an early rollup by its source's real links.** Serves NFR-PRF-05, FR-STR-06, design goal 4. Honours ADR-0022 Amendment 3 decision 4. Blocked by #332. Crates serat-index and serat-core. Update lowering.md §8. Build both prices of *The two prices*: the link price for the warning and the estimate shown, the mean price for the refusal, and the lower one for `exempt` in `bench/budget/src/bin/p2-query.rs`. Tests: the mean price equals its formula; the project query above has a mean price below the warn tier and a link price above it, warns and is bound; one with only the mean price above the tier does not warn and is bound; one with both above is exempt; a link price above 5,000,000 runs and a mean price above it is refused; a ten-note folder stays bound; `and`, `or`, `backlinks` and `outlinks` sources; an unnarrowed source is not counted. Report the cost of the counts, add the project query as an asserted row, and quote the dearest bound source found.

### Objections recorded

None yet; no teammate was consulted. To confirm: rust-core-dev the figures through the compiler and the bundled SQLite (the ordered aggregate needs 3.44 or later), test-engineer the row near the tier and who adds it, ~~product-analyst that decision 4 moves some hub-heavy queries above the tier with no change to the PRD's wording~~ (answered 2026-12-31: it did need one, PRD v1.28, and decision 4 is amended). The PRD's open question *Bound rollup sorts over mid-size folders miss 100ms* stays open until #333 lands; #334 closes it, citing this amendment.

## Amendment 4 (2026-12-30, task #339): the grouped pass reads fewer pages, through a changed index and a sorted visit

**Status:** ruled by the architect. Decision 1 is built by #343 and on `main` since 2026-12-31 (merge ccf5102); it merged with the index of Amendment 5, whose save condition was missed and waived by the owner for that merge (*Outcome* there). The rest is not on `main`. **The grouped pass of Amendment 3 is on #332's branch, `task/p2-332-grouped-rollup-lowering`, and is not merged: its second hosted Windows run missed acceptance 3 (*Outcome of acceptance 2 and 3*)**; everything below about its rows is about that branch. **Serves:** NFR-PRF-05, NFR-PRF-03, NFR-PRF-04, FR-STR-08, FR-STR-12, C-06. **Honours:** C-02, C-03, ADR-0002, ADR-0003, ADR-0010, ADR-0013, ADR-0019. Answers the miss that Amendment 3 sends back here.

**The miss.** Hosted run 52781415522, #332 at 69fd4ba. All p95 in ms, limit 100.

| Row | ubuntu-latest | windows-latest |
|---|---|---|
| `range-sum-rollup-meetings` | 55.7 | 118.5 |
| `range-sum-rollup-inbox` | 63.5 | 131.6 |
| `range-sum-rollup-inbox-in` | 52.8 | 118.5 |
| `range-sum-rollup-meetings-in` | 25.4 | 58.8 |

On windows-latest the three misses have medians of 110 to 123 ms, so they are not noise. Hosted windows-latest read 293 and 338 for the first two rows on `main`, without #332.

### Where the time goes

- **In `nv`.** For the inbox sum it takes about 31 of 52 ms, and 13,600 of the statement's 14,500 page reads. `base`, which #338 found costly for tasks, takes about 1 ms here, so not materialising it would gain nothing.
- **On Windows, partly in page reads.** A page read is a miss in the connection's 2 MB cache. Over 23 rows of the two hosted logs, `Windows p50 = 1.47 x ubuntu p50 + 1.74 ms per 1,000 page reads` fits with an rms error of 7% and a worst error of 16%. A plain ratio fits worse (12% and 25%). The page counts are from a local copy of the same vault. This is a fit, not a trace of the runner.
- **Two causes make the reads.**
  1. **`ix_fields_note_key(note_id, key, val_text)` does not hold `on_task`.** Since `INDEX_VERSION` 14 every pivot tests `on_task = 0`, so finding the governing row visits the table once, and reading its value visits it again. The index no longer covers what it was built to cover. **Every pivot in SQ pays this**, which is why the slow rows of both classes read `fields`.
  2. **`nv` visits the neighbours in the order the links name them**, so it returns to the same pages after they have left the cache.

### Decision

1. **`ix_fields_note_key` becomes `fields(note_id, key, on_task, val_text)`**, under the same name. `INDEX_VERSION` becomes 19, which costs one rebuild (ADR-0002). No statement changes.
2. **`nv` reads the distinct neighbours in id order**: `SELECT other AS id FROM nb GROUP BY other` in place of `SELECT DISTINCT other`. SQLite groups through a sort. If it ever did not, only the speed would change, because `total` and `avg` carry their own order.
3. **The reader's `cache_size` stays at 2 MB and `mmap_size` at 0** (architecture §2.2). See *Options considered*.
4. **No threshold, warn tier or row's gating changes.** The rows are asserted on Amendment 3's terms.
5. **A neighbour that lacks the value is dropped in `nv`, not in `rv`.** The join of the value's own field becomes `CROSS JOIN fields`, with `<value> IS NOT NULL` in `nv`'s `WHERE`. See *Is a second lever added now?*

### Measured, indicative only

The 20k benchmark vault, the statements the compiler emits on #332's branch, and the SQLite that rusqlite bundles; Linux container, 2 MB cache. Each cell is p50 ms, then page reads. Other work shared the machine, so the figure is from the quietest sitting; **the page counts are exact and repeat.** Every variant returned the same rows in the same order.

| Row | Today | Decision 2 | Decisions 1 and 2 |
|---|---|---|---|
| meetings, `out` | 46 · 13,558 | 35 · 5,912 | 32 · 4,035 |
| inbox, `out` | 52 · 14,460 | 40 · 6,144 | 38 (fastest run) · 4,303 |
| meetings, `in` | 21 · 7,325 | 16 · 4,661 | 13 · 3,044 |
| inbox, `in` | 42 · 15,247 | 30 · 6,176 | 24 · 4,116 |
| `type:project`, `in` | 65 · 23,989 | 47 · 6,547 | 38 · 4,612 |

Decision 1 alone, on rows whose statement does not change:

| Row | Today | Decision 1 |
|---|---|---|
| `all-notes-sort-by-field` | 45 · 8,603 | 30 · 6,209 |
| `tag` | 46 · 10,130 | 43 · 8,588 |
| `group-by-two-keys` | 48 · 7,559 | 43 to 48 · 7,117 |
| `group-by` | 32 · 6,788 | 29 to 32 · 6,810 |
| `open-tasks-sort-by-note-field`, with #338 | 36 · 10,092 | 34 to 38 · 9,917 |

**One lever serves both classes, unevenly.** The index helps every pivot, but #338's shape gains little from it: its own change took it from about 57 to 34 ms, and what is left is mostly tasks and the sort. #338 does not wait for this amendment.

**Cost.**

| Budget | Before | After |
|---|---|---|
| Index size | 8.27 MB of a 164 MB database | 8.57 MB |
| NFR-PRF-04, full rebuild, median of 3, three alternating sittings | 7.7 / 7.0 / 8.7 s | 7.5 / 6.6 / 7.8 s |
| NFR-PRF-03's interval, the 679-link hub note, 150 saves, p95, three alternating sittings | 15.7 / 23.2 / 20.8 ms | 27.3 / 22.6 / 18.5 ms |
| WAL frames per hub save | 684 | 684 |
| The same interval, `notes/Deprecating credential 2.md` (168 `fields` rows; the hub has 8), p50 | 22.2 / 18.5 / 18.5 ms | 22.6 / 18.4 / 20.5 ms |
| The same, p95 | 32.8 / 32.2 / 24.9 ms | 37.1 / 29.6 / 30.1 ms |
| WAL frames per save of that note | 481 | 481 |

The frames are equal, and they are the figure that load cannot move. The times differ by no more than the baseline differs from itself. That is a wide floor, so it does not exclude a cost of a few milliseconds. `prf03-save-to-index` itself was not run, because it needs the packaged application; it must pass before the index merges (*Acceptance*).

### Does it reach 100 ms on windows-latest?

**It is expected to, and it is not shown. If the runner behaves as the plain ratio says, there is no margin.** Local times are carried to ubuntu-latest by each row's own ratio in the run above (1.16 to 1.22), then to Windows in two ways: by the fit, and by the row's plain ratio in that run, as if fewer page reads bought nothing extra there. The tail, p95 over the median, was 1.07 for these rows in that run. The review found means of 1.07 to 1.14 over hosted Windows runs, and 1.37 for the inbox row in one (#338's branch).

| Row | ubuntu p50 | By the fit: tail 1.07 / 1.14 | By the ratio: tail 1.07 / 1.14 |
|---|---|---|---|
| meetings, `out` | 38 | 66 / 71 | 83 / 88 |
| inbox, `out` | 44 | 78 / 83 | 95 / **101** |
| inbox, `in` | 29 | 54 / 58 | 68 / 73 |

At the 1.37 tail the inbox row reads about 100 by the fit and 121 by the ratio.

**The acceptance rule is stricter than this table.** It scales a run to the slowest machine seen, and the run above was not quite that: its control read 38.1 ms against 39.6, a factor of 1.04. Under the rule the inbox row's 95 becomes about 98 and its 101 about 105.

- **Decision 2 alone is not enough:** the inbox row would read about 86 by the fit and 101 by the ratio.
- **The run above is of the slower class of runner,** so its speed is already in these figures. `folder-sort-by-in-rollup`, which reads no `fields`, had a median of 38 ms in it; the six hosted Windows logs read span 29.4 to 39.6. rust-core-dev reports a spread of up to 1.6 times on #338's shape.
- **`tag` stays close to the limit.** It read 97.8 ms p95 there and gains about 6% here. It may still go red on a slow runner; nothing in this amendment rules on it.
- The near-tier row of Amendment 3 was not measured with these changes.

### Is a second lever added now?

**Yes, one: decision 5.** The predicted margin is about zero, so each saving is judged by its risk and correctness, not its size. With decisions 1 and 2 in place the inbox row takes about 38 ms here, and the three candidates would save about 3.5 of it together. That would take the worst case above from 101 to about 92 ms.

| Candidate | Saving, inbox `out` | Correct in every case? | Risk | Ruling |
|---|---|---|---|---|
| Drop neighbours without a value in `nv` | 1.1 to 1.2 ms, and 0.7 to 1.2 on the other three rows | Yes, for a rollup that names a value: `rv` drops the same neighbours today. All four rows returned the same result. It does not apply to a `count` that names no field | The planner. The review of #332 found that a condition on a joined field in this `WHERE` let SQLite start from a value index. `CROSS JOIN` fixes the order, so the neighbours always lead; a plan test pins it | **In #332's brief** |
| No sidecar lookup for each link in `nb` | At most 1.5 ms | **No.** The form tried returned different rows: a link to an asset must count as its sidecar, once, and never as the row itself. A correct form maps after the pairs are distinct and removes repeats again; it is not measured | Wrong totals | Rejected: correctness |
| `ix_links_src(src_note, dst_note)` | About 1 ms, by the fit | Yes, an index changes no rows | NFR-PRF-03: 1,105 WAL frames for a hub save in place of 645, and 29 ms in place of 19 (Amendment 2). Hub saves here already read up to 27 ms p95 of the 50 | Rejected: risk to the save budget |

Decision 5 takes the inbox row to about 80 ms p95 by the fit and 98 by the ratio, at the 1.14 tail; scaled by the acceptance rule, 84 and 101. The margin is still thin, so the hosted run is the test.

### Acceptance

`folder-sort-by-in-rollup` is the **control**: it reads no `fields`, so neither decision changes it, and its median in a run tells how fast that run's machine was. The runner cannot be chosen, so every line below is judged with the control of the same run. *The three rows* are those that missed.

1. **Before the index merges:** `prf03-save-to-index` and `prf04-full-rebuild` pass. An A/B against the commit before it, at least three alternating sittings on one machine, covers the rebuild and a save of two notes: the 679-link hub and `notes/Deprecating credential 2.md`. WAL frames per save do not rise. **The noise floor is the range of the baseline's own medians across the sittings, and the PR states it.** The median of the new medians is above the old by no more than that floor. A floor over 5 ms for a save, or 2 s for the rebuild, proves nothing, and the A/B is repeated on a quieter machine. Above, the floors were 3.7 ms and 1.7 s.
2. **Hosted ubuntu-latest, #332's merge head:** besides the 100 ms assertion, the p95 of each of the three rows is at most **2.0 times the control's median**. That is 48 ms on the machine of the run above, whose control read 24.2, and 42 on one that reads 21.1.
3. **Hosted windows-latest, #332's merge head: two consecutive runs, and both pass.**
   - Every asserted row is at or below 100 ms p95 in both.
   - **On a fast runner the three rows are also scaled.** If the control's median `c` is below 39.6 ms, the slowest seen (job 160295088959, `main`), then `p95 x 39.6 / c` is also at or below 100. So a lucky machine cannot pass a row that a slow one would fail.
   - **They are the first two runs of that head.** The PR quotes every run of it, with its control. A run that misses is a miss: it is not repeated until it passes, and it comes back here. Only a run that produced no figures is replaced. A new commit on the head starts the count again.

### Does #332 merge now?

**No. It waits.** Its branch asserts `range-sum-rollup-inbox-in`, which is red on windows-latest.

- **ADR-0013 does not let it through.** Condition 4 admits a correctness fix, and this is an optimisation.
- **The owed list does not either.** ADR-0019's amendment of task #297 needs a PR that changes no product code.
- **Turning the row back to reported is barred** by Amendment 3 and ADR-0019 §2.

It is a real improvement, 2.5 times on these rows, and waiting costs little because the levers are small. Order: **#338**, which clears the row that is red on `main`; **this amendment and the index**; then **#332**, rebased, with decisions 2 and 5 in it.

### If it still misses

Then no lever that is safe and measured is left, and the choice is the owner's, with the product-analyst. The options:

1. **Keep the 100 ms and leave the phase NO-GO** until a faster form is found.
2. **Lower the warn tier,** so that these queries warn and are exempt. It changes the PRD, and it exempts other shapes that pass today.
3. **Change the rule that hosted windows-latest asserts this budget.** *A question for the owner. The rule is in force until it is answered, and nothing here relaxes it.*
   - **The rule today:** `prf05-query-shapes` is `Always` on ubuntu-latest and windows-latest (ADR-0019, note of task #242), and the gate protocol has no conditional GO. **So a red on hosted windows-latest is a failed gate job**, and the phase is NO-GO while it lasts.
   - **What bears on changing it:** hosted windows-latest is not gate eligible, so a green there is not the gate figure either; RM-1's, scanner on, is still owed. But report-only is earned under ADR-0019 §2 by three conditions on recorded runs, and only (a), the runner's eligibility, is on record. A median above the limit is not run-to-run spread, so this miss would not support (b).

An RM-1 run of `p2-query` would inform that choice more than another hosted run.

### Outcome of acceptance 2 and 3 (2026-12-31, #332 at 4c27583)

**Acceptance 3 is missed. #332 does not merge on this ADR's authority, and the run is not repeated.** The conditions above were written before the figures and are unchanged. Windows-latest, p50 / p95 / max in ms; *scaled* is `p95 x 39.6 / c`:

| Row | Run 52891381084, control 38.5 | Scaled | Run 52894572118, control 29.3 | Scaled |
|---|---|---|---|---|
| `range-sum-rollup-meetings` | 55.6 / 65.3 / 78.6 | 67.2 | 43.8 / 44.7 / 48.3 | 60.4 |
| `range-sum-rollup-inbox` | 64.1 / 70.5 / 73.5 | 72.5 | 52.7 / 83.9 / 105.2 | **113.4** |
| `range-sum-rollup-inbox-in` | 43.4 / 48.5 / 50.3 | 49.9 | 34.0 / 39.9 / 44.4 | 53.9 |

- **What was missed is the scaled line, for one row in one run.** Unscaled, every asserted row is at or below 100 ms p95 in both runs, so the job is green.
- **Acceptance 2 holds:** on ubuntu-latest the inbox row read 28.6 ms p95 with a control of 15.9, and 56.3 with 32.0.
- `main` reads far more for the same queries: 183 and 233 ms p95 for meetings and inbox on hosted windows-latest at ccf5102, with a control of 26.3.

**The cause: probably the runner, not proven.**

- *For the runner.* The inbox row's fastest run and median, 50.8 and 52.7 ms, are where the control puts them; only some of its 50 runs are slow. In the same job `group-by` and `group-by-two-keys` have the same kind of tail (69.2 and 89.1 ms p95, 103.9 and 105.2 at most), and neither uses the grouped pass. The meetings row is the same statement over another folder and had no tail. Nor had the inbox row in the first run (1.10 times the median) or on ubuntu-latest (1.05).
- *How usual it is.* The saved logs hold 24 hosted Windows jobs, with 338 rows whose median is between 25 and 160 ms. In 9 of them (2.7%) the p95 was 1.40 times the median or more, most often in the `open-tasks` rows. On ubuntu-latest it was 1 of 217. The inbox row's 1.59 is the fourth largest.
- *Why it is not proven.* The job prints summaries only, not when each slow run happened or what else the machine did. The query could have a slow case of its own that this run met.

**No safe measured lever is left.** The candidates rejected above would save about 2.5 ms together on the development container. One gives wrong totals and the other costs the save budget. If a stall adds a fixed time, this run would have needed a median of about 43 ms in place of 52.7. A faster form would also not stop a stall. So the choice is the owner's.

**The options, checked against this run:**

| Option | Does it still hold? | What it costs |
|---|---|---|
| 1. Keep the 100 ms and the phase NO-GO until a faster form is found | Yes | #332 stays out. Users keep the slow form, two to three times the budget on hosted Windows, though a form that is about four times faster exists. #333 and #335 wait. No faster form is known |
| 2. Lower the warn tier | It can be done, but no longer fits the finding | The tier would have to be under 159,144, the inbox row's price. The PRD then stops promising 100 ms for these rollups over about 2,800 notes, although they met it unscaled in both runs. Other queries would warn for nothing: open tasks sorted by a note field are priced at 195,460 and read 54 and 73 ms p50 |
| 3. Hosted windows-latest stops asserting this budget | **No. It does not touch this miss.** The hosted assertion passed twice | It would give up a working check for every row, and #332 would still not meet acceptance 3 |
| 4. **New: the owner waives the scaled line, for this merge only,** as was done for the save condition of Amendment 5 | It is the option that this run adds. It relaxes no budget: 100 ms stays asserted for all three rows on both runners | A condition set in advance is set aside. The gated job may go red now and then: at the speed of the slowest runner the inbox median is 66 to 71 ms, so a p95 of 1.40 to 1.52 times the median breaks the limit. A red then blocks merges and the gate until it is ruled on |

**Recommended: an RM-1 run first, then option 4 if it passes and option 1 if it does not.** The run is `p2-query --assert` at 4c27583 with the scanner on, and it passes if the three rows are at or below 100 ms p95. RM-1 is the machine the gate figure comes from, so it answers the question that a hosted runner cannot. Options 2 and 3 are not recommended.

- **It needs #332's branch.** `main` has the correlated form, reports the two `out` rows without asserting them, and does not have the `in` rows. A run of `main` in the same sitting is useful as the figure before, and for every other row.
- **It is not the gate figure.** That is taken on the gate head, after the merge.
- **To settle the cause,** `p2-query` would have to print each run's time in order. That is a change to the bench only. It is worth having before the next such miss, and it does not reopen this one.

**What waits for this choice:**

| Waits | Why |
|---|---|
| NFR-PRF-05 at the P2 gate | The bound rollup rows miss on `main` |
| #333, the two prices | The code does not need the grouped pass. But its project row is asserted, and in the correlated form that query took 240 ms; and a link price below the mean brings more queries under a limit that the correlated form misses |
| #335, the near-tier row | It needs the grouped pass and the link price |
| #334, closing the PRD's question on mid-size folders | It needs the figures of both |

**#357, the price of tags joined by `or`, does not wait.** #360 does not either: for that task the rule on `base` in Amendment 6 stands by itself.

### Options considered

1. **A larger page cache for the reader.** Rejected. The application opens a connection for each query (`open_reader`), so its cache starts empty, while the benchmark keeps one warm. At 64 MB the warm inbox row fell from 52 to 47 ms and to no page reads. On a new connection 16 MB gave no gain in time and still read 6,840 pages. It would improve the benchmark and not the product. The benchmark's figures otherwise hold for a new connection: about 1 ms more, with these changes too.
2. **`mmap_size`.** Rejected. It gave no gain here on a new connection. Its gain on Windows is unmeasured and could be real, but §2.2's objections stand: an I/O error becomes a crash, and a mapped file gets in the way of the rebuild that replaces it.
3. **`fields(note_id, key, on_task)`, without `val_text`.** Smaller (5.2 MB) and slightly faster for rollups. Rejected: `tag` compares `val_text`, so it rose from 46 to 50 ms and from 10,130 to 11,845 page reads, on the row nearest the limit.
4. **An index that holds every value column, with a one-seek read.** Rejected. At 12.5 MB it gave the rollup rows no clear gain over the smaller indexes, and every coercion that rewrites a value would write it.
5. **`ix_links_src(src_note, dst_note)`.** Still rejected, as in Amendment 2: it saved about 500 more page reads and costs a hub save about 460 WAL frames.

### Task text (rust-core-dev)

> **[P2/impl] Index the task flag in `ix_fields_note_key`.** Serves NFR-PRF-05, NFR-PRF-03, NFR-PRF-04. Honours ADR-0022 Amendment 4 decision 1, ADR-0002, ADR-0003. Crate serat-index. Not blocked by #332; after #338, so that `main` is green first. `ix_fields_note_key` becomes `fields(note_id, key, on_task, val_text)`; `user_version` and `INDEX_VERSION` 19, with the version note and the index comment in `001_init.sql`; the architecture §4.6 version row and §3's index table. Tests: the index columns, the rebuild from 18, and a plan pin that the subquery for the governing row uses the index as a **covering** index, so that a later column cannot undo this unseen. **Done when** acceptance 1 holds and no asserted row regresses in an A/B.

> **[P2/impl] #332, continued: visit the neighbours in id order.** Serves NFR-PRF-05, FR-STR-12. Honours ADR-0022 Amendments 3 and 4. Blocked by the index task. Crate serat-sq, `emit.rs`, with lowering.md §5 pass 4. `nv` reads `SELECT other AS id FROM nb GROUP BY other`. **Decision 5:** where the rollup names a value, that value's field is joined by `CROSS JOIN`, ahead of the other joins, with `<value> IS NOT NULL` in `nv`'s `WHERE`, and `rv` no longer tests it. It is the one exception to the rule that no condition on a joined field goes there. The filter's fields stay `LEFT JOIN`, because a missing field can satisfy a filter; a value read from `tasks` needs only the condition. A plan test on the 20k vault pins that `nv` starts from the neighbours and never from a value index, for `in` and `out`. On merging #338, `base` is `NOT MATERIALIZED` only when no grouped pass reads it (`per_note && grouped_ctes.is_empty()`). `lowering_diff.rs` covers all three: a neighbour with no value, one whose value did not coerce, a filter that a missing field satisfies, a filter on the value's own field, and every aggregate; with a `from tasks` query that has an early rollup and an early note field. **Done when** acceptance 2 and 3 hold, both `out` rows are asserted, and every run of the head is quoted in the PR.

### Objections recorded

None yet. rust-core-dev supplied #338's figures and the spread between runners. To confirm: rust-core-dev the index through the real writer and `prf03-save-to-index`; test-engineer the control row and the lines drawn from it (2.0 times and 39.6 ms), which are this amendment's and not budgets. The review of this amendment (task #339) found that two passes could be collected by reruns, that the tail was optimistic, that 48 ms fitted one machine, that the hub note has few fields, and that a sentence understated a hosted red; the text above answers each.

## Amendment 5 (2026-12-30, task #346): a tag is looked up in a small index of each note's tags

**Status:** ruled by the architect; built by #343 and on `main` since 2026-12-31 (merge ccf5102, with the tag test #347). **Item 4 of *Before merge* was missed, and the owner waived it for that merge only** (*Outcome of items 3 and 4*). **Serves:** NFR-PRF-05, NFR-PRF-03, NFR-PRF-04, FR-STR-06, C-06. **Honours:** C-02, C-03, ADR-0002, ADR-0010, ADR-0019.

**The question.** `from #permanent` read 97.8 to 100.5 ms p95 on hosted windows-latest: to find a note's inline tags the statement reads every link of the note. #344 (branch `task/p2-344-tag-query`, unmerged) lists the tag links once instead. It read 49.5 ms there, but its review found it much slower where a vault has inline tags and unresolved links, which the benchmark vault has not. The review tried an index led by the tag.

### Decision

1. **A new partial index, led by the note:** `CREATE INDEX ix_links_tag ON links(src_note, dst_fold) WHERE kind = 'tag'`.
2. **The lowering does not change.** Every tag condition keeps today's `EXISTS`, which SQLite then answers from this index alone. #344's listing is not merged.
3. **It ships in #343's change,** under the same `INDEX_VERSION` 19.

It is disjoint from `ix_links_unresolved(dst_fold)`, whose predicate is `dst_note IS NULL AND kind <> 'tag'`: a tag is only ever in the new one, and an unresolved link only in the old. Link resolution never reads or writes the new one, because it changes `dst_note` alone and skips tags.

### One form for every case

| Where the tag stands | Form |
|---|---|
| Alone; under `and`, `or` or `not`; beside a selective `where` | `EXISTS`, one seek in `ix_links_tag` for each note that the statement tests, then that note's own tags |
| `file.tags has #t`, `note.file.tags has #t` in `from tasks` | The same |
| `file.tags` as a cell | Its own subquery, which now finds the tag links by the index and visits only their rows |

**Why no case is slower than `main`.** The statement is the same and tests the same notes in the same order. Only the lookup inside changes: it reads a note's tag entries where it read all of the note's links and visited each one's row. There is no list to build first, so a selective query pays nothing for a common tag.

### Folding

The index stores `dst_fold`, which `fold_case` wrote, and the query compares it with `fold_case` of the tag, in SQLite's binary order. That is the comparison of today, so no result changes. Subtags are the range from `t/` up to `t0`, on the same folded text: `#hot` finds `hot/x` and not `hotel` or `hot-x`.

Two limits exist already, and the index neither causes nor cures them. A frontmatter tag is compared with ASCII folding only (lowering.md §4). The parser reads inline tags in ASCII letters only, so an inline `#über` is not a tag today, although SQ accepts it in a query.

### Measured, indicative only

SQLite as rusqlite bundles it, 2 MB cache, Linux container with other work on it. Fastest of 11 runs, in ms. All columns have #343's `fields` index. The *mixed* vault is the 20k benchmark vault with 1/6 of its links turned into tags (`hot` in about half of the notes) and 1/6 into unresolved links. All forms returned the same rows.

| Query, *mixed* vault | `main` | #344's listing | Listing, index led by the tag | **Ruled** |
|---|---|---|---|---|
| `from #permanent` | 44.0 | 34.3 | 21.6 | **24.7** |
| `from #hot` | 36.9 | 36.4 | 23.5 | **22.3** |
| `from #hot where due = ...` | 0.43 | 16.3 | 3.4 | **0.39** |
| `from #hot where type = "project"` | 4.6 | 19.9 | 7.0 | **3.8** |
| `from #hot and folder:"notes"` | 21.5 | 30.0 | 15.9 | **13.9** |
| four tags by `or` | 70.7 | 99.8 | 42.4 | **42.7** |
| `from not #hot` | 35.8 | 36.2 | 23.1 | **21.3** |
| `type:project and not #hot` | 3.7 | 18.9 | 5.8 | **2.9** |
| open tasks, `note.file.tags has #hot` | 78.3 | 56.4 | 42.9 | **44.2** |

- **22 queries on three vaults** (benchmark, mixed, and one with a single tag family) were compared, 66 cases. The ruled form was faster than `main` in 65. The other, `#hot where due = ...` on the third vault, read 0.48 ms against 0.45 by the fastest run and 0.48 against 0.49 by the median, which is noise.
- **On the benchmark vault `from #permanent` fell from 43 to 21 ms,** within 4% of #344's listing and with the same 4,023 to 4,026 page reads. The fit of Amendment 4 then gives about 46 ms on hosted windows-latest. That is a prediction.
- The planner chose the index with current statistics, with none, and with statistics from before the vault had any tag.

### Cost

| | Without | Led by the tag | **Ruled** |
|---|---|---|---|
| WAL frames of a whole save through the writer, note with 10 tags | 24 to 28 | +8 to +9 | **+1** |
| The same, 50 tags | 25 to 31 | +3 to +32 | **+1 to +5** |
| The same, 200 tags | 40 to 67 | +4 to +63 | **+5 to +8** |
| Index size, 36,700 tags | none | 0.59 MB | **0.59 MB** of 163 MB |

A note's tags lie together in this index, so what a save adds follows the size of that note's own tags. Led by the tag, the cost follows how far apart the tags sort: at 200 tags the reviewer measured +59 to +63 frames when they are scattered, and +4 to +19 when they are clustered. That is what ruled out a wider `ix_links_src`, whose frames came from re-resolving a hub note's inbound links, which no tag takes part in. Building the index took 10 to 17 ms in two runs and 235 in a third. The frames combine the review with a second run: 22 notes, 100 saves each, every save adding or removing one tag, on the benchmark vault with 1/6 of its links turned into tags. The ranges are over notes with short and long tag names, of the median for each note; the review's figures are 59 to 67 without the index at 200 tags, and led by the tag +32 at 50 scattered tags and +4 to +63 at 200, the last over single saves.

**What the extra frames cost.** A frame is 4,120 bytes. Over six alternating sittings of 150 saves, on a loaded Linux container:

| Note | Added frames, median | Added bytes | Median save, without and with | p95, median of the sittings, without and with |
|---|---|---|---|---|
| 10 long tags | 1 | 4 KB | 1.33 and 1.30 ms | 5.6 and 6.1 ms |
| 50 short tags | 1 | 4 KB | 1.65 and 1.68 ms | 3.6 and 6.1 ms |
| 50 long tags | 5 | 21 KB | 1.78 and 1.89 ms | 5.6 and 5.9 ms |
| 200 short tags | 5 | 21 KB | 3.27 and 3.44 ms | 8.2 and 9.5 ms |
| 200 long tags | 7 | 29 KB | 3.75 and 4.01 ms | 9.3 and 7.4 ms |

The differences between the medians are smaller than the noise floors, 0.3 to 1.6 ms, and the p95 values move both ways. The estimate they give is 0.02 to 0.04 ms for a frame, about 0.25 ms for the dearest note. With or without the index, no sitting's p95 was above 11.5 ms, against the 50 of NFR-PRF-03. Windows was not measured; condition 4 of *Before merge* covers it.

### The estimate

**It needs no new term.** The review was right that §8 omitted the cost of #344's listing. With no listing there is nothing to add: a tag counts two probes for each row, one seek in `ix_links_tag` and one in `ix_fields_note_key`, and that is now what it does. Before, the first one stood for about eleven link rows. lowering.md §8 says so when the index lands.

### Before merge

1. `prf03-save-to-index` and `prf04-full-rebuild` pass. The A/B of Amendment 4's acceptance 1, with its noise floor, also saves a note with 50 inline tags and one with 200, through the real writer. The same edits run with and without the index, at least 100 saves for each note. **The median rise is at most 10 WAL frames for a note with inline tags, and 0 for the hub and for `notes/Deprecating credential 2.md`.** The PR also states the largest rise of a single save.
   - **Why there is a cap.** The time check cannot see a cost below its noise floor, which may be up to 5 ms. Frames hardly depend on the load of the machine, so they show a small cost, and one that grows with something other than the note itself, as the wider `ix_links_src` did with about 460.
   - **Why 10.** The index may take 1% of NFR-PRF-03, 0.5 ms, from a save; that share is a judgement. At 0.035 ms a frame it is 14 frames. The cap is 10, about 0.35 ms and 41 KB, so that it still holds on a machine where a frame costs 1.4 times as much. It is one number for every size, because the budget is.
   - **It was 5 at first.** That came from plain SQL, which showed +1, +1 and +4, without the writer. Through the writer, 200 tags add 5 to 8 by the median and up to 10 in one save, and 50 long tags add 5, up to 7 in one save. So 5 had no margin at 50 tags and failed at 200, for a cost of about 0.25 ms. At 10 the margin is 5 frames at 50 tags and 2 at 200.
   - **What it does not do.** It does not prove the column order, since clustered tags pass it in either order. The schema and the plan pins do that.
2. On the fixture below, no query of the table is slower than `main` by more than the noise floor.
3. Hosted: `tag` is at or below 100 ms p95 on windows-latest in the first two runs of the merge head, every run quoted.
4. Hosted windows-latest, first completed run of the merge head: the note with 200 long inline tags is saved through the real writer, with and without the index, in one job on one machine, in three alternating sittings of at least 100 saves for each arm. All three must hold:
   - the median rise is at most 10 WAL frames, as in condition 1;
   - with the index, the p95 of every sitting is at or below NFR-PRF-03's 50 ms;
   - the median of the three sitting medians with the index is at most 5 ms above that without.

   A miss blocks the merge and is not rerun away; the PR quotes both arms. The 5 ms is a coarse limit, about ten times the expected cost, so that a noisy runner can still decide it: it catches a gross slowdown on Windows, and the frames catch a small one.

#### Outcome of items 3 and 4 (2026-12-31, task #362)

**Item 4 was missed. The index and the tag test merged because the owner waived the miss, not because the condition was met.** The items above are unchanged. The owner's decision of 2026-12-31:

> Tag index (#343) and tag test (#347): yes, merge both into main despite the missed save condition, and record both misses (64.8 ms and 52.2 ms, against 50 ms).

The note with 200 tags on hosted windows-latest, p95 of each of the three sittings, in ms:

| Run | Commit | With the index | Without | Item 4 |
|---|---|---|---|---|
| 52826174913 | aa577ac, the merge head | 24.3 / 17.3 / 16.9 | 28.4 / 17.2 / 17.0 | Held |
| 52826203772 | aa577ac | **64.8** / 24.7 / 24.2 | 68.1 / 22.0 / 23.3 | **Missed** |
| 52847591229 | 1f551e9, the follow-ups of #353 | **52.2** / 28.8 / 34.9 | 52.5 / 27.7 / 33.7 | **Missed** |
| 52833725742 | e460f94, the same branch | void | void | None: the method had been changed, and it distorted the figures |

- **What was missed** is the second line of item 4, the p95 of every sitting, by the first sitting of each run. The other two lines held in all three valid runs: a median rise of 5 frames, and a rise of the median save of +0.16, +0.77 and -0.02 ms.
- **The run that held does not cancel the misses.** It was the first of the merge head to finish, and the second is the same commit. A miss is not rerun away, in either order.
- **The second run's step timed out** after these figures were printed, during the notes that follow.
- **The cause is not known.** In both sittings that missed, the arm without the index was over 50 ms too. That is evidence that the index is not the cause, and not proof.
- **One more set in run 52847591229** left out the WAL truncate that the harness makes before every save. With the index it read 21.2 / 19.8 / 17.6 ms. It is another method, so it is not a pass of item 4.

**Item 3 held.** `tag` read 32.9 and 49.4 ms p95 on hosted windows-latest in the first two runs of the merge head (52826174913 and 52826203772), against 100.

**The waiver covers this one merge.** It does not change item 4, its limits or NFR-PRF-03, and a later change that misses a condition cannot cite it.

**The fixture (#347) must contain:**
- **Frequency:** an inline tag in at least half of the notes, one in about 500, one in none, and at least 1/6 of all links unresolved.
- **Boundaries of the range:** `hot`, `hot/sub`, `hot/sub/x`, `hot-x`, `hotel`, `hot0`; `#Hot` beside `#hot`.
- **Place:** a tag only inline, only in frontmatter, in both, twice in one note, on a task line, in a sidecar.
- **Not tags:** `[[hot]]` resolved and unresolved, `[[hot/sub]]`, `#hot` in code.
- **Size:** one note with 50 inline tags and one with 200.
- **Its own digest,** apart from the 20k vault, whose digest is pinned and whose figures would otherwise lose their history.

### Options considered

1. **#344's listing.** Rejected: under a selective condition it took 0.4 ms to 16, because it reads every link without a target.
2. **The index led by the tag, with a listing.** Rejected, though it is faster for a rare tag over a wide source: by up to 3.5 ms for the tag alone, and by 13 for open tasks (44 ms against 56, and 119 on `main`). The compiler cannot tell a selective `where` from a wide one, and there the list costs 2 to 5 ms against 0.4; it also writes more on a save, and needs a second form for `and` and `not`.
3. **Both indexes.** Rejected: two indexes to write on each save and two forms to keep equal, for the gains of option 2 on queries that the ruled form already puts well under the limit.
4. **A second branch under version 19.** Rejected. An index built between the two merges would already say 19, so it would never be rebuilt and would lack the second index without any sign. One change, or two versions.

### Task text (rust-core-dev), for #343's branch

> **[P2/impl] #343, extended: index each note's tags.** Serves NFR-PRF-05, NFR-PRF-03, NFR-PRF-04, FR-STR-06. Honours ADR-0022 Amendments 4 and 5, ADR-0002, C-03. Crate serat-index, as its own commit on #343's branch, merged with it. `ix_links_tag` as in decision 1, in `001_init.sql` with the version 19 note; add it to the indexes that the writer drops and rebuilds around a bulk load; the architecture §3 index table and §4.6 version row; lowering.md §4 (tags) and §8 (`probes`). serat-sq's SQL does not change; its plan lists the index. Take #344's cases for `lowering_diff.rs` and its fixture notes, not its lowering. Tests: the bulk load restores the index; opening an index of version 18 rebuilds it to 19 **with** `ix_links_tag` (an index already built from this branch says 19 and may lack it, so developers delete theirs by hand); plan pins that a tag alone, under `and`, `or` and `not`, in `file.tags has` and in `from tasks` searches `ix_links_tag` as a **covering** index, before and after `ANALYZE`; the boundary tags of the fixture. **Done when** *Before merge* holds.

### Objections recorded

**code-reviewer, on the first text:** the cap of 5 frames fails through the writer, no test covered the step from 18 to 19, and the cost of the tag-led index held for scattered tags only. All three accepted; see *Cost* and *Before merge*. No other teammate was consulted. This rules against the shape the reviewer of #344 tried, on the figures above. To confirm: code-reviewer the selective cases, rust-core-dev the save figures on #343's own build, test-engineer the fixture.

## Amendment 6 (2026-12-30, task #356): an `or`'s tags are looked for together (#349); some task queries are to start from the notes (#360, not built)

**Status:** ruled by the architect, and split in two on 2026-12-30:

| Decision | Task | State |
|---|---|---|
| 1, one lookup for an `or`'s tags, and 3, `NOCASE` | #349 | This text merges with their code |
| 2, a task's note is asked once | #360 | **Not built.** Task queries keep the statement of before, but for decision 3 |
| 4, when `base` is copied | whichever of #332 and #360 needs it | A rule for both |

The sections below were written before the split, when #349 held all of it: `c0e82f1`, `28e1151` and `fceed09` are its earlier commits, and none of them merges as it was. **Serves:** NFR-PRF-05, FR-STR-06, C-06. **Honours:** C-03, ADR-0010, ADR-0019. **Replaces** decision 2 of Amendment 5 ("the lowering does not change"): for these two shapes, and for the comparison of the `tags` field in every tag condition. There is still no listing.

**The question.** With `ix_links_tag`, hosted windows-latest read `tagged-four-tags-or` at 95.3 and 121.3 ms p95 and `tagged-open-tasks-note-tag` at 87.5 and 115.8, in two runs. #349 changes the first statement, and #360 is to change the second.

### Decision

1. **One `or`, one lookup: accepted.** The tags that one `or` of a `from` joins share one `EXISTS` on body tags and one on the `tags` field. A note's tag entries are read at most once each, where they were read once for each tag that failed to match. No case found reads more than before.
2. **(#360, not built.) The note is asked once in a task query: accepted, but narrowed, and under `not done` the list of notes comes from the open tasks.** All of these must hold:
   - a `where` condition, joined by `and` at the top, looks something up about the note and reads no column of the task;
   - every other such condition is a lookup of that kind, or reads `done` alone;
   - **the query reads no early field,** a field of the note that a `where`, `sort`, view `group by` or `on` needs, directly or through any chain of lets. With one, the statement of `main` stays, and only decision 3 changes it: see *With a sort by a note field*;
   - **no index can drive the `from` source:** there is none, or its `indexes` are empty. A `type:`, `folder:`, `backlinks` or `outlinks`, alone, under `and`, or in an `or` of nothing else, keeps the order of before.

   **The last condition is missing in `c0e82f1`,** which looks at `where` only. `from tasks in backlinks([[x]])` therefore lists the notes of every task first, and a selective source takes 8 ms in place of 0.3.

   **The notes drive in every case. How they are listed depends on `done`:**

   | The `where` asks | The list |
   |---|---|
   | `not done` | From `ix_tasks_open`, named with `INDEXED BY`, grouped by `+note_id`. See below |
   | `done` | `SELECT DISTINCT +note_id`. The `+` keeps SQLite from walking `ix_tasks_note` and visiting every task |
   | neither | `SELECT DISTINCT note_id`, as in `c0e82f1` |

   ```sql
   nf AS MATERIALIZED (              -- each note with an open task, asked once
     SELECT n.id AS note_id, <the note's columns that the query reads>
     FROM (SELECT note_id FROM tasks k INDEXED BY ix_tasks_open
           WHERE (k.done = 0) GROUP BY +note_id) AS t0
     CROSS JOIN notes n ON n.id = t0.note_id
     LEFT JOIN notes a ON a.sidecar_path = n.path
     WHERE <the source> AND <the lookups about the note>),
   base AS NOT MATERIALIZED (        -- the tasks of the notes that passed, note by note
     SELECT ... FROM nf CROSS JOIN tasks k ON k.note_id = nf.note_id WHERE (k.done = 0))
   ```

   **Lets are allowed,** in `select`, `where` and `sort`, unless they reach an early field. A condition that reads a let is applied after `base` in every form, so it does not count among the conditions above. See *One task for each note, and lets*.
3. **The `tags` field is compared with `COLLATE NOCASE`** in place of `lower(x.val_text)`, against the same lower-case parameters. Both fold ASCII letters only. They agreed on 300,000 random pairs, and differ only for a value that holds a NUL character, where `lower` stops. This is the further lever that `tagged-four-tags-or` needs; see *Is the margin enough*.
4. **`base` is `NOT MATERIALIZED` only when exactly one later CTE or the final `SELECT` reads it.** See *The grouped pass*.

### Measured, indicative only

The tagged variant of #347, Linux container under load. Median p50 / p95 in ms, five alternating sittings. `aa577ac` is the state before #349. All forms returned the same rows in the same order.

The narrowed column has the source condition of decision 2 and the statement of `c0e82f1`; the list for `not done` is measured in the next two sections.

| Query | `aa577ac` | `c0e82f1` | Narrowed |
|---|---|---|---|
| four tags by `or` | 62.0 / 75.5 | 43.1 / 49.0 | 38.8 / 47.5 |
| open tasks, `note.file.tags has #hot` | 59.4 / 67.7 | 31.0 / 36.5 | 31.7 / 38.9 |
| the same, in `not type:area` | 56.3 / 67.8 | 31.7 / 36.5 | 29.2 / 40.1 |
| the same, in `type:note`, a third of the notes | 16.8 / 21.0 | 19.1 / 24.6 | 19.9 / 21.8 |
| the same, in `folder:"notes"`, half of the notes | 20.8 / 25.8 | 20.4 / 24.1 | 24.8 / 29.8 |
| the same, in `type:area` | 1.2 / 1.5 | **9.8 / 13.6** | 1.2 / 5.3 |
| the same, in `backlinks([[Activation 16]])` | 0.3 / 0.4 | **8.2 / 12.1** | 0.3 / 0.4 |

- The narrowed column does not have decision 3. Where the statement is the same as in another column, the difference is noise. By the fastest run the wide sources read 15.9 and 20.1 before and 16.9 and 19.0 with the notes driving, so the narrowing gives nothing up.
- A selective `where` (`due = ...`, `note.title = ...`) read the same before and after, 1.6 and 3.8 ms.
- **Decision 3,** as SQL by hand on four tags by `or`, two sittings of 41 runs: 41.6 / 46.8 and 41.3 / 47.7 before, 30.6 / 38.0 and 28.1 / 33.7 after.

### One task for each note, and lets

**The second text of this amendment let the open tasks drive** and join the list, so that no done task was read. The review of `fceed09` found two faults. They have one cause: the tasks then arrive in the order of `due`, so neighbours belong to different notes, and all work for each task, the join as well as a let, misses the page cache. Read note by note, the tasks of a note come together. The note-driven form now has the pinned list, which was what it lacked when few tasks are open.

SQL by hand, `sort due` unless said, fastest / median of 21 runs in ms (9 for lets), all rows equal:

| Vault and query | Before | Open tasks drive | **Ruled** |
|---|---|---|---|
| Benchmark, 50,372 open | 47.4 / 48.6 | 30.1 / 31.1 | **31.4 / 32.0** |
| One open task in each of 10,595 notes | 16.4 / 16.8 | 32.0 / 33.7 | **19.4 / 20.0** |
| One in each of 20,002 notes | 28.7 / 29.1 | 53.3 / 54.5 | **29.0 / 29.3** |
| 59 open, in 20 notes, no statistics | 0.3 / 0.3 | 0.3 / 0.4 | **0.3 / 0.3** |
| 60 open, one in a note with 30,000 done | 0.5 / 0.6 | 0.6 / 0.6 | **3.0 / 3.1** |
| Benchmark, sort by `let d = due` | 58.4 / 58.9 | 67.3 / 68.9 | **43.1 / 44.0** |
| Benchmark, sort by a rollup let | 398 / 418 | 842 / 991 | **380 / 403** |

- **One task for each note is accepted, within the limit of #360's condition 2.** The list saves nothing there, and the compiler cannot know that without reading the data. A slow Windows runner took about 2.2 times the time measured here for the target row (109.3 ms against 48.6), so that is about 44 ms against 37, and about 64 in both forms with a task in every note. With the open tasks driving it was about 120, over the limit.
- **A note with 30,000 done tasks costs 3 ms,** about 7 on that runner, because its done tasks are read. Accepted, for the same reason as *With a sort by a note field*.
- **A let read by `where` or `sort`** runs for every open task, in either form. Note by note it was no slower than before on the benchmark, and up to 5 ms slower with one task for each note; see *What a rise may cost*. **A let that only `select` reads** runs after the limit, for 500 rows, so it never mattered: through the compiler, 55 ms before and 28 to 40 at `fceed09`.
- **Sorts other than `due`** gain from the change too: by text, 49 ms before, 56 with the open tasks driving, 33 as ruled.

### What a rise may cost (#360)

This text first accepted up to 5 ms here and forbade any rise above the noise in its conditions. Settled: **a rise is accepted, up to a limit.** rust-core-dev measured the ruled form through the compiler, with one task in each of 10,595 notes. Fastest run in ms, noise 0.3 to 1.4:

| `not done`, a note tag, sorted by | `aa577ac` | Ruled |
|---|---|---|
| `due` | 24 | 27.5 |
| a let | 28 | 31 |
| a let of that let | 32 | 36 |
| a rollup let | 76 | 81 |

**Why a rise is right.** On this vault the reader waits 3 to 5 ms longer for an answer that stays well inside the budget, except by the rollup. On an ordinary vault, with several tasks for each note, the same change takes the target row from 87.5 and 115.8 ms p95 to an expected 76 to 92. The first is not noticed; the second is the budget.

**The limit, for #360 only, set on 2026-12-30.** Both parts bind:

- **The fastest run rises by no more than 4.5 ms.** That is a tenth of the 100 ms of NFR-PRF-05 on a slow Windows runner, 10 ms, divided by the 2.2 by which that runner is slower than this machine. The budget and the 2.2 are given; the tenth is a judgement.
- **A case whose p95, scaled to the slow runner, was at or below 84 ms before is still at or below 84 after.** Proposed by code-reviewer and adopted: the first part alone would let a case that meets the budget leave it.

**The figures above were known when the limit was set.** `due` and the first two lets pass the first part, the let of a let by only 0.5 ms, which is within the noise. The second part has not been measured. **The rollup let, at 5 ms, misses.** An earlier text of the same day also allowed 10% of the time before, which only the rollup needed. No reason for it was found that does not rest on that case, and a query already over the budget has the least claim to more time, so it is removed.

**The limit does not change after the next measurement.** A miss changes the code. For the rollup, the compiler can see a sort by a rollup and keep the statement of before; that gives up little, 398 ms against 380 on the benchmark.

**The rollup is over the budget on a slow runner either way,** at about 167 ms before and 178 after. This change neither causes nor cures that; the grouped pass of #332 is what does.

### Few open tasks among many done

`not done` is selective in a vault that has been used for some years, and that case must be served. The review of `c0e82f1` found `from tasks where not done and note.file.tags has #hot` going from 355 to 116,578 pages, and from 0.2 to 24 ms, with 59 open tasks among 77,530, in 20 notes: the note-driven form read every done task.

Measured on copies of the tagged variant with `done` changed. Fastest / median of 15 runs in ms, one sitting, written as SQL by hand, decision 3 in every column, all rows equal. *No statistics* means an empty `sqlite_stat1`.

*The last column is the second text's form, with the open tasks driving. The form ruled now reads the same 0.3 ms for the 59, 7.1 and 4.8 ms for the 1% (6.5 and 4.5 before, in that sitting), and 3.0 and 2.0 ms for the note with 30,000 done.*

| Open tasks | Before | `c0e82f1` | Open tasks drive |
|---|---|---|---|
| 50,372 of 77,530, the benchmark | 46.4 / 46.9 | 26.5 / 27.6 | **28.2 / 28.7** |
| 59, in 20 notes, fresh statistics | 0.3 / 0.3 | 0.3 / 0.3 | **0.3 / 0.3** |
| the same, no statistics | 0.3 / 0.3 | 4.0 / 4.2 | **0.3 / 0.4** |
| the same, statistics from before the change | 4.2 / 4.3 | 3.9 / 3.9 | **0.3 / 0.4** |
| 775 (1%), spread over 735 notes | 4.6 / 4.6 | 5.3 / 5.4 | **5.1 / 5.1** |
| the same, no statistics | 4.5 / 4.6 | 8.4 / 8.6 | **5.0 / 5.2** |
| 60, one of them in a note with 30,000 done | 0.3 / 0.4 | 2.4 / 2.4 | **0.3 / 0.4** |
| that, no statistics | 0.3 / 0.3 | 7.4 / 7.6 | **0.3 / 0.4** |

- **The list never depends on the statistics:** it is read from `ix_tasks_open`, which holds open tasks only. The done tasks read are those of the notes that pass. The sizes differ from the review's 24 ms, which this copy did not reproduce; the cause is the same.
- **`done` needs no such list.** No index holds the done tasks, so every form reads all tasks, about 7 ms. With 775 done tasks: 7.7 ms before, 8.3 in `c0e82f1`, 7.3 with the `+`. With 27,158: 31.6, 24.3 and 24.2.
- **`tagged-open-tasks-note-tag` on a slow Windows runner,** 109.3 / 115.8 ms before. The ruled form takes 0.66 of the time here, which gives about 72 / 76 ms. Scaled from the hosted run of `c0e82f1` by the control rows below, and 1.10 times as slow as that form, it is about 92 ms p95. Both are predictions, and they lie on either side of the 84 of its hosted condition: that run decides. Keeping the order of before leaves the row over 100.

**A source that no index drives is accepted.** `tasks in not notes` goes from 5 ms to 11 beside `not done`, and from 5 to 7 beside `done`: the list of notes costs that much whatever the source is. But `not notes` can never return a task, since every task is in a note. The sources of this kind that do, `assets` for a sidecar's tasks, a tag, or `not type:`, gain: `assets` went from 30 to 23 ms and, in the form of `c0e82f1`, `#seldom` from 52 to 23 and `not type:area` from 52 to 28. Excluding `not notes` by name would add a rule for a query with no answer.

### With a sort by a note field

**An early field keeps `main`'s lowering (#338), with or without a lookup beside it.** `main` already lists each note once there, to join its fields, and asks the lookup once for each note. So the ruled form has nothing left to save when most tasks are open, and it pays for a join of 50,000 tasks to a wide list, in the order of `due`.

`where not done and note.file.tags has #hot ... sort note.status`, p50 / p95 in ms, measured by #349's author:

The last column, here and in the two tables below, is the form with the open tasks driving, which has since been replaced. Nearly the form ruled now (`DISTINCT` with an order, for `GROUP BY`) was run on this query too, on a busy machine: 50 ms against 40 for `main`'s, by the fastest run. So the rule stands.

| Vault | `aa577ac`, as `main` | The form for `not done` |
|---|---|---|
| Most tasks open | **37.6 / 42.4** | 51.6 / 58.8 |
| the same, no statistics, p50 | **42.6** | 53.9 |
| 59 open among many | **8.2 / 9.5** | 0.4 / 0.5 |

**Against the 100 ms, on a slow Windows runner.** The closest hosted row, `open-tasks-sort-by-note-field`, reads about 1.9 times its local p50 there (67.8 ms against 36). By that factor, which is an estimate:

| | Most tasks open | 59 open |
|---|---|---|
| `main`'s form | 71 / 81 | 16 / 18 |
| The form for `not done` | **98 / 112** | 1 / 1 |

One choice risks the budget on an ordinary vault; the other costs some milliseconds where the query is cheap. A second run, on a busier machine, gave the same order: 47 and 67 ms p50 with most tasks open. With few open, the worst p95 of `main`'s form was 14 ms, for a note with 30,000 done tasks and no statistics.

**The same without a lookup (#358): no change.** rust-core-dev measured `main` as it is, p50 in ms:

| `not done`, sorted by a note field | Before #338 | `main` | The form for `not done` |
|---|---|---|---|
| Most tasks open | 58 | **36** | 64 |
| the same, with a text condition | 44 | **29** | 86 |
| 59 open, one note with 30,000 done tasks | 0.5 | **4.5** | 0.6 |

`main` does read the done tasks of its notes, as was suspected. The worst p95 with few open tasks was 13 ms, so it needs no fix.

**A third form was tried:** `main`'s order, with the lookup asked before the fields are joined. It read 40 ms p50 against 47 with most tasks open, and no better than `main` with few open and no statistics. Not taken: it is a third statement to keep equal, for a row already under the limit. It is the first candidate if a hosted run shows this shape over it.

### Is the margin enough for four tags by `or`?

**Not with `c0e82f1` alone.** Run 52834715290 read 43.1 / 52.9 ms on windows-latest, and 34.5 / 42.5 for the open tasks, but its runner was faster. Over 13 rows that #349 does not mean to change, the slow run 52826203772 took 1.82 times as long at p50 and 1.85 at p95. Scaled to it, four tags are at about 78 / 98 ms and the open tasks at about 63 / 79: a gain at p50 of about 32% and 43%, as here. These are estimates. The ratio ranged from 1.61 to 2.20 between rows, so 98 may as well be over 100.

Decision 3 took another 26% to 32% off the p50 here, and 19% to 29% off the p95. That would put four tags at about 70 to 80 ms p95 on that slow runner. It is a prediction, and the hosted condition of #349 tests it.

### The grouped pass (#332)

With a list of notes, `nf`, `base` is `NOT MATERIALIZED`, because one stage reads it once. The grouped pass of Amendment 3 reads it at least twice: once for each direction (`nbo`, `nbi`), and again in `l1`. Hence, for the rebase of #332:

> `base` is `NOT MATERIALIZED` if the statement has `nf` **and** no rollup is computed in the grouped pass. Otherwise it is `MATERIALIZED`.

It holds for either reason to have `nf`, an early field (#338) or a lookup (#360), and whichever table drives. The rows are the same in both forms, so no differential test finds a mistake here; a test must read the SQL. By hand, a pass of that shape over the open tasks read 125 and 130 ms p50 with a copied `base` and 132 and 141 without. Without the pass, the copy costs about 12 ms.

### The estimate and the tiers

**The formula was kept at first, as an upper bound that no longer described these two plans closely. For tags joined by `or` it is lowered since 2026-12-31 (task #357, below).** The estimates here are those of before.

| Row | Estimate | Lookups the plan makes, about |
|---|---|---|
| four tags by `or` | 203,022 | 82,000: two for each note, not eight |
| open tasks, note tag (#360) | 232,590 | 118,000 at most: the tag is asked once for each note |

- **It is safe:** too high a price never lets an expensive query through. The refusal at 5,000,000 is far off for either shape.
- **The cost is a false `expensive` warning** on both, which the statements of before give too. Neither #349 nor #360 adds or removes one.
- **It was not lowered with #349,** because the price also decides what warns and what the budget binds, which needed the product-analyst. PRD v1.28 rules it.

**The price of tags joined by `or` (2026-12-31, task #357; built): two lookups for each row for every four tags or part of four.** For `k` tags sharing one lookup, `2 x ceil(k / 4)`: in `tagged()`, `self.probes += 2 * tags.len().div_ceil(4)`. One to four tags count 2, five to eight count 4, 200 count 100.

- **Two for any number of tags would be wrong.** The plan does stay at two index searches, up to the 200 operands that lowering.md §8 allows. But each tag entry that a search finds is compared with every tag of the `or`, up to three comparisons a tag, and that work grows with `k`.
- **Measured, indicative only:** a synthetic index with the shipped schema, 20,000 notes, about 2.7 tags a note, none of them asked for, so that every comparison is made. Hand-written SQL, SQLite 3.55.0 through the Python driver, loaded container, fastest of 7 runs. The price is turned into ms at the 0.5 µs a lookup that the warn tier assumes.

| Tags | Read, ms | Two flat, ms | As ruled, ms | Before #357, ms |
|---|---|---|---|---|
| 1 | 13 | 30 | 30 | 30 |
| 4 | 21 | 30 | 30 | 90 |
| 8 | 30 | 30 | 50 | 170 |
| 16 | 60 | 30 | 90 | 330 |
| 50 | 177 | 30 | 270 | 1,010 |
| 200 | 580 | 30 | 1,010 | 4,010 |

- **With two flat, 50 tags would take 177 ms with no warning.** As ruled, an `or` of 17 tags or more over 20,000 notes warns.
- **No price rises,** and four tags fall from 203,022 to about 68,000 (arithmetic), so that row stops warning.
- **It assumes few tags a note.** With about 21 tags on every note, one tag read 62 ms and four 115, above the price in either form. No price here looks at how many tags a note has.
- **The refusal moves.** Before, about 125 tags over 20,000 notes were refused. Now 200 are priced at about 2,020,000 and run, in about 0.6 s here.
- **The 100 ms binds an `or` of any length,** as before, because it has no rollup. From some 25 tags it misses here. No row holds that, and none is asked for: nothing suggests that such a query is in use.
- Tags joined by `and`, and a tag condition in a `where`, each keep their own two.

### Before #349 merges (decisions 1 and 3)

1. Both are in the code and in lowering.md §4. lowering.md does not describe decision 2, and no task query changes but for `NOCASE`.
2. `lowering_diff` compares the `or` sources, and a frontmatter tag in capitals, with a non-ASCII letter, and at each edge of the subtag range.
3. Hosted windows-latest, the first two runs of the merge head, both quoted: **`tagged-four-tags-or` is at or below 100 ms p95, and at or below 84 when scaled** as below. A miss is not rerun away: it comes back here.

`tagged-open-tasks-note-tag` is **not** a condition of #349. It stays over the limit on a slow runner until #360 merges: 87.5 and 115.8 ms p95 in the two runs before.

### Before #360 merges (decision 2)

1. It is in the code and in lowering.md §5.
2. **Cost, through the compiler, against the commit before it,** by the fastest of at least 21 runs, in alternating sittings:
   - with one open task in each of 10,595 notes, and with one in each of 20,002: a note tag beside `not done`, sorted by `due`, by `let d = due`, by a let of that let, and by a rollup let, each rise by **at most 4.5 ms,** and each whose scaled p95 was **at or below 84 ms** before still is. Here the scale is 115.8 ms, the target row's p95 in slow run 52826203772, divided by its p95 on the benchmark in the same sitting, at the commit before;
   - on the benchmark, none of these four is slower by more than the noise floor;
   - with 59 open tasks among 77,530, sorted by `due`: at most 1 ms in all, with fresh statistics, with none, and with stale ones;
   - with one open task in a note with 30,000 done: a rise of at most 4.5 ms.
3. **Tests.** Without an early field, `per_note` is false for a note tag beside each of `type:`, `folder:`, `backlinks`, `outlinks` and `#x and type:`, and true for no source, `not type:`, `#x` and `#x or type:`. `not done`, `done` or neither, with a note tag **and** a sort by a note field, gives the statement of before. The `not done` list is read from `ix_tasks_open`, and the tasks from `ix_tasks_note`, in all three states of the statistics. `lowering_diff` runs the task queries with those sources, and also on an index with few open tasks.
4. Hosted windows-latest, the first two runs of the merge head, both quoted: **`tagged-open-tasks-note-tag` is at or below 100 ms p95, and at or below 84 when scaled.** A miss comes back here; option 8 is the next lever.

### How a hosted figure is scaled

The PR multiplies the row's p95 by the median p95 ratio of the control rows, slow run 52826203772 over its own run. **84 is 100 divided by 1.19,** the spread of those ratios.

**The control rows,** named on 2026-12-30, before any hosted figure of the new head was read. The 13 rows of the first text do not serve: decision 3 changes every statement with a tag. These ten have no tag and read 20 to 100 ms p50 in the slow run, so that neither timer noise nor an exempt rollup decides:
- `all-notes-paged`, `all-notes-sort-by-field`, `all-notes-shown-rollup`, `all-notes-sort-by-rollup-remainder`;
- `group-by`, `group-by-two-keys`;
- `folder-sort-by-rollup`, `folder-sort-by-in-rollup`;
- `open-tasks`, `open-tasks-sort-by-note-field`.

Their SQL is the same, byte for byte, in `aa577ac` and `28e1151`; each PR shows that it still is at its own merge head. A row whose SQL differs is left out, and named.

**The limit stays at 84,** set before these rows were chosen. In the two earlier runs their p95 ratios had a median of 1.34 and 1.98, and the largest was 1.18 and 1.12 times the median, so 1.19 still covers them. They scale `c0e82f1` higher than the 13 rows did: four tags to about 105 ms p95 and the open tasks to about 84. So the first is over the limit without decision 3, and the second has little room.

### Options considered

1. **`c0e82f1` as it is.** Rejected for the selective sources above.
2. **Let the notes drive only for a source that is wide by its row count.** Rejected: the compiler would read the data, and the figures for `type:note` and `folder:"notes"` show nothing to win.
3. **Share the lookup in `where` as well,** for `file.tags has #x or file.tags has #y`. Not now: no measured row needs it, and `from` says the same.
4. **Ask a tag of the source once for each note,** `from tasks in #hot`. Not now: it read 53 ms p50 here before and 54 after, so it gains nothing from #349. It is the next candidate if a hosted run shows it over the limit; no hosted row measures it.

5. **Keep the order of before whenever `done` or `not done` is asked.** Rejected: the row that misses asks `not done`, and would stay at about 109 / 116 ms on the slow runner.
6. **An index `tasks(note_id, done)`.** Rejected: with it, the form of `c0e82f1` gained 3 ms on the benchmark and nothing for the note with 30,000 done tasks (2.4 ms). It would be `INDEX_VERSION` 20, so one more rebuild for every vault, and an entry to write for each task of a saved note. That cost was not measured, since the ruled form needs no index.
7. **Drop the note drive.** Rejected for the reason of option 5.

8. **Read the open tasks in the order of `due` and stop at the limit.** Not now. With a sort by `due` and a common tag it read 4 ms on the benchmark, against 31. With another sort, or a rare tag, it read 62 to 93 and 33 to 65, against 24 to 33. It is the lever for the target row if a hosted run misses, only for a sort by `due`, and it would need a ruling on rare tags.

### Objections recorded

**code-reviewer, on `fceed09`:** the form of the second text doubles the time with one task for each note, and slows lets that a `where` or `sort` reads. Both accepted, and the form is replaced; see *One task for each note, and lets*. The second text did not exclude such lets: it named early fields only.

**code-reviewer, on `c0e82f1` and the first text:** `done` can itself be selective, and the first text of decision 2 let the notes drive beside it. Accepted; see *Few open tasks among many done*. The review also confirmed decisions 1 and 3: the shared `EXISTS` was never slower (four tags by `or` fell from 111,000 pages to 52,000), 17,998 fuzzed comparisons were equal, and `NOCASE` agreed with `lower` on 16 tags as the parser stores them.

**rust-core-dev, building #349:** the ruled form is slower for a query that also sorts by a note field. Accepted; see *With a sort by a note field*. The measurement of #358 settles the case without a lookup, which the text before this left open.

No other teammate was consulted beyond the author's note on `base`. To confirm: rust-core-dev decisions 2 and 3, code-reviewer the selective sources, ~~product-analyst whether the price should follow the plan~~ (answered 2026-12-31, PRD v1.28, task #357).

## Amendment 7 (2026-12-31, task #438): a tag condition reads one table

**Status:** ruled by the architect, not built; `INDEX_VERSION` 21. **Serves:** FR-STR-06, FR-NAV-03, FR-STR-10, NFR-CMP-01, NFR-PRF-05. **Honours:** C-03, ADR-0002, ADR-0010, ADR-0019. **Replaces** the second lookup of Amendments 5 and 6, the one in the `tags` field, and the limits named in Amendment 5, *Folding*.

**The question.** `#été` finds `#Été` in the text and not `tags: [Été]`, because the field is compared with `NOCASE`, which folds ASCII only, and C-03 allows no function that does more.

### Decision

1. **The index writes each value of a note's own `tags` property also as a `links` row** of kind `tag`, with `field_key` `tags` and `dst_fold` from `fold_case`. The row in `fields` stays for every other use of the field.
2. **A tag condition is one `EXISTS` on `links`,** answered from `ix_links_tag`; an `or` of tags still shares one. `file.tags` reads the same rows, property tags first.
3. **The price stays two lookups for every four tags** (task #357). It is then an upper bound.
4. **The characters of a tag** in the lexer are those of the parser, by one function in serat-core. The rule and the measurements are in architecture.md §9.3, *Ruling (task #438)*.

### Alternatives considered

- **A folded column in `fields`:** it would also have to go into `ix_fields_note_key`, which every field row pays for, and there would still be two lookups.
- **A table of its own for tags:** clean, and counts of outlinks would then read no tag rows. It also moves the tags of the text, their index and every reader. It is the way out if the outlink shapes miss their budget.
- **Leaving the difference and writing it down:** the user sees a note with the tag and no result.

### Consequences

- In a trial on the 20k vault, tag conditions took about a quarter of the time, and counting the outlinks of every note took 175 ms in place of 142, because a note's tag rows are read too. The hosted runners decide before the merge.
- `links` grows by one row for each property tag: 35,008 beside 220,367 on that vault.

### Objections recorded

None yet: rust-core-dev and test-engineer have not been asked. The coordinator gives them the brief before anything is built.
