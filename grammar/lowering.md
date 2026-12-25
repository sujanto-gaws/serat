# SQ lowering

**Serves:** FR-STR-05, FR-STR-07, FR-STR-08, FR-STR-09, FR-STR-12, FR-BIN-04, FR-VIW-05, FR-VIW-07, NFR-PRF-05 · **Honours:** C-03, C-06, ADR-0001, ADR-0003, ADR-0010, ADR-0021, ADR-0022
**With:** `grammar/sq.ebnf` (syntax), `grammar/conformance.md` (expected rows)

How a parsed query becomes one SQLite statement. `serat-sq` does all of this without a database: it takes the query text and a `SchemaProvider`, and returns either errors or a statement, its parameters, its columns, a plan and any warnings. serat-index runs the statement.

The rows and the shape described here are normative. The exact SQL text and the alias names are not.

## 1. Rules that hold for every query

1. **One statement.** The compiler builds one `WITH ... SELECT` and has no way to return two (FR-STR-08, ADR-0010).
2. **No text from the query enters the SQL.** Strings, numbers, dates, field names, type names, tags and folders are all bound parameters. Result columns are called `c1`, `c2`, ..., and headings travel beside the statement. The only text that varies is chosen from the compiler's own constants (FR-STR-09).
3. **No SQL function is registered.** Only SQLite built-ins are used, so there is nothing for a query to call into (C-03).
4. **Every condition is true or false.** A missing value never makes a condition unknown (§4).
5. **The order of the rows is total.** Every sort ends in `path`, then the task id.

## 2. Parameters

| Parameter | Bound to |
|---|---|
| `:p1`, `:p2`, ... | Literals and names from the query. Equal values share one parameter |
| `:today` | The user's **local** date, from the caller. `date('now')` is not used: it is UTC, and it would make tests depend on the clock |
| `:this` | The id of the note that holds the query. Without one, `this` is the error `no-this` |
| `:link1`, ... | The id a `[[link]]` resolves to, found by serat-index's own resolver in the same read snapshot, so SQ and backlinks cannot disagree. NULL if unresolved: the query returns no rows for it and warns |
| `:cap` | The row limit: the smaller of the query's `limit` and the engine's cap plus one. The extra row tells the view that the result was cut |

Resolving a link is a lookup made before the statement runs, as the `spec_hash` check of ADR-0021 is. Neither is part of the compiled query.

## 3. Kinds

A field's kind decides which column holds its value, so it must be known when compiling.

| Kind | Column | Declared in a type note as |
|---|---|---|
| Text | `val_text` | `text` |
| Num | `val_num` | `number` |
| Date | `val_date` | `date` |
| Bool | `val_bool` | `boolean` |
| List | one row per item | `list` |

**Which types apply.** `type:x` gives {x}. `and` intersects, `or` unites, and `not`, a tag, a folder or a link gives no information. If every branch is typed the source is **typed**; otherwise it is **untyped**. An empty intersection is the error `empty-source`. In a rollup, the filter `type = "x"` as a top-level condition makes the linked rows typed.

| The field is | On a typed source | On an untyped source |
|---|---|---|
| declared, one kind | that kind | that kind, if every type that declares it agrees |
| declared with several kinds | undeclared, warning `kind-conflict` | the same |
| not declared | **error `unknown-field`** | undeclared, warning `undeclared-field` |

**An undeclared field has a value in the column its own literal chose at index time.** The compiler never guesses which. The query says so, in one of these ways:

- A comparison takes the kind of its other side: `rating >= 4` reads `val_num`, so a note with `rating: high` does not match.
- `number(rating)`, `text()`, `date()` and `boolean()` name the column. They select; they do not convert.
- Shown alone, the field shows `val_text`. Sorted alone, it sorts numbers first, then text.
- Anywhere else, `kind-needed` asks for one of the above.

A comparison between different kinds is `kind-mismatch`. A Text field compared with a value outside its declared `values` warns with `unknown-value` and runs, because looking for such notes is legitimate.

## 4. Values and conditions

| SQ | SQL | Note |
|---|---|---|
| `a = b`, `a != b` | `IS`, `IS NOT` | `status != "done"` keeps a note with no status |
| `a = literal`, in a positive place | `=` | Same rows as `IS`, and it can drive an index |
| `a < b` and the like, `in` | the operator | Missing on either side is false |
| the same under `not`, or as a value | `ifnull(..., 0)` | So `not (due < x)` keeps undated notes, and a Bool cell is never blank |
| a Bool field alone | `val_bool`, wrapped as above | Missing is not true |
| `list has v` | `EXISTS` on `fields` | A join would multiply the row. On an undeclared field it looks at every occurrence |
| `file.tags has #t`, `from #t` | `EXISTS` on body tags or the `tags` field; equal to `t`, or from `t/` up to `t0` | `0` is the character after `/`, so the range is exactly the subtags |
| `folder:"f"` | `path >= 'f/' AND path < 'f0'` | The same device, on the path index. Case-sensitive |
| `date + 7d` | `date(x, '+7 day')` | The modifier is built from the parsed number and bound |
| `date + 1mo`, `1y` | the same with `'floor'` | 31 January plus a month is 28 February. **Needs SQLite 3.46 or later** |
| `date - date` | difference of `julianday(date(x))` | Whole days |
| `a / b` | real division | By zero is missing |
| `links_to(f, t)` | `EXISTS` on `links` by `field_key` and `dst_note` | Frontmatter fields only |

A positive place is a `where` condition reached through `and` and `or` alone. There, SQL cannot tell unknown from false, so the wrapper would change nothing except to hide the index.

Text comparison is exact. `contains`, `starts_with` and `ends_with`, tags in frontmatter and text sorting ignore case for ASCII letters only, because SQLite's own functions do no more and rule 3 forbids adding one. Tags in the body use `dst_fold` and so fold all of Unicode.

## 5. The seven passes

None of them loops over anything but the query's own text.

**1. Resolve the source.** Rows come from `notes n`, or from `tasks k JOIN notes n`. A sidecar row stands for its asset (ADR-0005): `LEFT JOIN notes a ON a.sidecar_path = n.path` supplies the asset's path, name, size and date, and an asset that has a sidecar is not returned a second time. The fields are the sidecar's, and so are the bytes a write would patch.

**2. Collect the referenced field keys**, once each, per row source. The main query and each rollup have their own set.

**3. Plan one `LEFT JOIN` per key** (ADR-0003).

```sql
LEFT JOIN fields f1 ON f1.note_id = n.id AND f1.key = :p1
  AND f1.id = (SELECT min(x.id) FROM fields x WHERE x.note_id = n.id AND x.key = :p1)
```

**The last line is required.** A scalar key can occur twice in a note, in frontmatter and again in the body, and joining on the key alone would return the note twice. The lowest `fields.id` governs (ADR-0021): rows are inserted frontmatter first, then in body order. The key is repeated in the join so that SQLite may start from `ix_fields_key_date`, `_num` or `_text` when a condition is selective. A `List` field is never joined.

**4. Lower rollups to correlated scalar subqueries.** `out` reads `links` by `src_note`, and maps a linked asset to its sidecar. `in` reads by `dst_note`, for the row or its asset.

```sql
(SELECT total(...) FROM notes t [JOIN tasks tk ON tk.note_id = t.id] [the joins of pass 3 for t]
 WHERE t.id IN (SELECT <linked note> FROM links l ... WHERE l.src_note = base.note_id)
   AND t.id <> base.note_id AND <filter>)
```

`IN` counts a note linked three times once. The row itself is not its own neighbour. Over nothing, `sum` and `count` are 0, and `min`, `max` and `avg` are missing.

**5. Bind lets in CTEs.** `base` holds the source, the pivots and every `where` that uses no let. A let that uses only fields goes in `l1`; one that uses a let of `l1` goes in `l2`, and so on, so each is computed once. A condition on a let applies at the next level up. So a rollup runs only for rows that passed the plain conditions. The CTEs are `MATERIALIZED`, because otherwise SQLite may copy a rollup into each place that names it.

**6. Choose the value column** from the kind (§3).

**7. Emit.** The final `SELECT` takes the last CTE and adds the provenance columns (§6), the list values, the order and the limit. Lists are sent as `json_group_array`. This is a transport format for one cell; ADR-0003's objection to JSON was to storing and filtering on it.

- A `group by` clause becomes `GROUP BY`. Select and sort may then use only the keys and aggregates; anything else is `not-grouped`.
- A view's `group by` becomes a column `grp` and the first sort key. The rows do not change.
- `sort` is ascending unless told otherwise, and `NULLS LAST` in both directions.
- Without `select`, the one column is `title`, or `text` for tasks. An asset with no sidecar has no title, so `title` falls back to the file name.

## 6. Provenance: what a writable cell carries

For the patch contract (task #234). Per row:

| Column | Meaning |
|---|---|
| `note_id` | The note whose bytes a write would change: the sidecar, for an asset |
| `base_hash` | `notes.hash` of that note when the row was read, for the stale guard (FR-VIW-07) |
| `patchable` | 1 if that row is a Markdown file. **0 for an asset with no sidecar**, whose bytes must never be written (FR-BIN-19) |
| `path` | The path to show: the asset's own, where there is one |
| `task_id` | On task rows only |

And for each selected column that is a scalar field:

| Column | Meaning |
|---|---|
| `cN` | The value |
| `cN_fid` | `fields.id` of the governing row; NULL if the note does not have the field |
| `cN_raw` | `val_text`, the literal as written. If `cN` is NULL and `cN_fid` is not, the value did not coerce, and the view shows this text |
| `cN_n` | How many rows the key has in this note |

A cell's anchor is (`note_id`, `cN_fid`, `base_hash`). The column description says whether a column has one, so a view need not infer it:

| Cell | Editable |
|---|---|
| Field with `cN_n` = 1 | Yes, by its field id |
| Field with `cN_n` = 0 | Only by creating it (FR-VIW-08), if the row's type declares it |
| Field with `cN_n` > 1 | No. Editing the first of several would be a guess |
| List, attribute, let, rollup, or anything after a `group by` clause | No anchor |

`base_hash` belongs to the note and is therefore the same for every cell of a row. The cells of a grouped result have no single source.

## 7. The reference query

```sq
from type:project
where status != "done" and lens has "pm"
let remaining = rollup(out.tasks[status != "done"].est, sum)
let slipping  = due < today() + 7d and remaining > 8
select title, status, owner, due, remaining, slipping
sort slipping desc, due asc
as board group by status
```

It compiles to the following, which was run on the fixture and returns the rows in conformance.md §3.1, case `reference`. Aliases are renumbered and repeated columns are cut for reading.

```sql
WITH base AS MATERIALIZED (
  SELECT n.id AS note_id, n.hash AS base_hash, n.kind = 'note' AS patchable,
         coalesce(a.path, n.path) AS path, coalesce(n.title, n.file_name) AS n_title,
         f1.id AS f1_id, f1.val_text AS f1_text,                          -- status
         f2.id AS f2_id, f2.val_text AS f2_text,                          -- owner
         f3.id AS f3_id, f3.val_text AS f3_text, f3.val_date AS f3_date   -- due
  FROM notes n
  LEFT JOIN notes a ON a.sidecar_path = n.path
  LEFT JOIN fields f1 ON f1.note_id = n.id AND f1.key = :p2
    AND f1.id = (SELECT min(x.id) FROM fields x WHERE x.note_id = n.id AND x.key = :p2)
  LEFT JOIN fields f2 ON ...
  LEFT JOIN fields f3 ON ...
  WHERE n.type = :p1
    AND NOT (n.kind = 'asset' AND n.sidecar_path IS NOT NULL)
    AND f1.val_text IS NOT :p3
    AND EXISTS (SELECT 1 FROM fields x
                WHERE x.note_id = n.id AND x.key = :p4 AND x.val_text = :p5)
), l1 AS MATERIALIZED (
  SELECT base.*,
         (SELECT total(tk.est) FROM notes t JOIN tasks tk ON tk.note_id = t.id
          WHERE t.id IN (SELECT coalesce(sc.id, d.id)
                         FROM links l JOIN notes d ON d.id = l.dst_note
                         LEFT JOIN notes sc ON sc.path = d.sidecar_path
                         WHERE l.src_note = base.note_id)
            AND t.id <> base.note_id
            AND tk.done = 0) AS v1                                        -- remaining
  FROM base
), l2 AS MATERIALIZED (
  SELECT l1.*, (ifnull(f3_date < date(:today, :p6), 0) AND ifnull(v1 > :p7, 0)) AS v2
  FROM l1                                                                 -- slipping
)
SELECT note_id, base_hash, patchable, path, f1_text AS grp,
       n_title AS c1,
       f1_text AS c2, f1_id AS c2_fid, f1_text AS c2_raw,
       (SELECT count(*) FROM fields x WHERE x.note_id = l2.note_id AND x.key = :p2) AS c2_n,
       ...                                                                -- owner, due
       v1 AS c5, v2 AS c6
FROM l2
ORDER BY grp ASC NULLS LAST, v2 DESC NULLS LAST, f3_date ASC NULLS LAST, path ASC
LIMIT :cap
```

In a task's scope `status` is `open` or `done`, taken from `tasks.done`. The raw character is `marker`. So `status != "done"` means what it says, and it lowers to the literal `done = 0`, the condition of the partial index `ix_tasks_open`. Any other value there is the error `unknown-value`.

## 8. The plan: what a query costs, before it runs

Design goal 4. The compiler returns these with the statement:

| Field | Meaning |
|---|---|
| `source` | Type, tag, folder, link, tasks, or a scan of all notes |
| `pivots` | Field joins, P |
| `probes` | `EXISTS`, `len` and per-cell counts, E |
| `rollups` | For each: direction, whether it reads tasks, and its own pivots |
| `stages` | Let levels |
| `row_cap` | The bound of `:cap` |
| `deps` | What the kinds were taken from (below) |

serat-index adds an estimate from `sqlite_stat1`: S, the rows the source selects, and D, the mean number of links per note. The work is then at most about

    S x (1 + 2P + E)  +  S x (sum over rollups of 1 + D x (3 + 2 x pivots of the rollup))

index lookups. Nothing in it depends on the data except S and D, because the grammar has no recursion and a rollup is one hop. It is an estimate and not a promise: D is a mean, and a hub note exceeds it. The inspector shows the plan, the estimate and the real statement. Queries run on the read-only pool, never on the writer or the editor's path (ADR-0001, design goal 2).

**`deps`.** ADR-0021 has the executor compare the `spec_hash` of each type the query consulted. An untyped source consults every type: a new type that declares `rating` changes the kind of `rating`. So `deps` also lists each field looked up on an untyped source, with the kind found (or undeclared, or conflicting), and the executor compares those too.

**Limits.** Beyond any of these the query is refused with `too-large`: 16 KiB of text, 40 distinct keys in one row source, 8 rollups, 32 lets, 64 levels of nesting. SQLite joins at most 64 tables, which fixes the second. The others are chosen, not measured.

### Measured, indicative only

A synthetic index: 20,000 notes (700 projects, 4,000 task notes), 80,000 tasks, 220,000 links. SQLite 3.55.0 through the Python driver, warm cache, dev container, 25 runs each. **Not gate numbers**; TC-036 produces those on the benchmark vault (NFR-PRF-05: 500 rows, p95 under 100 ms).

| Query | Rows | p50 ms | p95 ms |
|---|---|---|---|
| reference | 274 | 12.6 | 17.7 |
| typed, 3 fields, 500 rows | 500 | 5.3 | 7.2 |
| typed, 20 pivots, 500 rows | 500 | 20.5 | 21.1 |
| range on typed Date | 492 | 9.5 | 9.8 |
| untyped, all notes, 3 fields | 500 | 72.6 | 77.1 |
| tag | 500 | 62.6 | 64.8 |
| folder | 500 | 3.5 | 4.6 |
| open tasks | 500 | 37.2 | 37.6 |
| rollup, 700 projects | 500 | 30.4 | 34.1 |
| rollup over all notes | 500 | 669.3 | 693.0 |
| fold | 30 | 35.3 | 37.2 |

- A date range on an untyped source starts from `ix_fields_key_date`, which is FR-STR-05's indexed range scan. With `from type:x`, the planner started from `ix_notes_type` instead.
- **A rollup over every note is far outside the budget.** It is legal, it is predictable from the plan (S is the whole vault), and it does not block typing. Whether the view should warn, or refuse, above some estimate is for TC-036 to inform. The remedy in the query is a narrower source.

## 9. Diagnostics

Each has a code, a byte range in the query text and a message. An error stops the compile and nothing runs (FR-STR-07). The first syntax error is the only one reported; kind errors may be reported together.

| Code | Raised when |
|---|---|
| `lex-error`, `syntax-error` | No token, or no production, fits |
| `bad-date` | A date literal is not a calendar day |
| `unknown-type`, `unknown-field`, `unknown-function` | The name does not exist there |
| `unknown-value` | A task `status` other than open or done. As a warning, a value outside a field's `values` |
| `kind-mismatch`, `kind-needed` | §3 |
| `wrong-arity` | A function has the wrong number of arguments |
| `let-before-definition`, `duplicate-name` | A let is used above its line, or takes a name in use |
| `not-grouped` | A plain field after `group by`, or an aggregate without one |
| `empty-source` | The source can select no row |
| `no-this` | `this` where no note holds the query |
| `too-large` | §8 |

Warnings: `undeclared-field`, `kind-conflict`, `unknown-value`, and `unresolved-link` when parameters are bound.
