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
