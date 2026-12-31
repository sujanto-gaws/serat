# SQ lowering

**Serves:** FR-STR-05, FR-STR-07, FR-STR-08, FR-STR-09, FR-STR-12, FR-BIN-04, FR-VIW-05, FR-VIW-07, NFR-PRF-05 · **Honours:** C-03, C-06, ADR-0001, ADR-0003, ADR-0010, ADR-0021, ADR-0022
**With:** `grammar/sq.ebnf` (syntax), `grammar/conformance.md` (expected rows)

How a parsed query becomes one SQLite statement. `serat-sq` does all of this without a database: it takes the query text and a `SchemaProvider`, and returns either errors or a statement, its parameters, its columns, a plan and any warnings. serat-index runs the statement.

The rows and the shape described here are normative. The exact SQL text and the alias names are not.

## 1. Rules that hold for every query

1. **One statement.** The compiler builds one `WITH ... SELECT` and has no way to return two (FR-STR-08, ADR-0010).
2. **No text from the query enters the SQL.** Strings, numbers, dates, field names, type names, tags and folders are all bound parameters. Result columns are called `c1`, `c2`, ..., and headings travel beside the statement. The only text that varies is chosen from the compiler's own constants (FR-STR-09).
3. **No SQL function is registered.** Only SQLite built-ins are used, so there is nothing for a query to call into (C-03).
4. **A value can be missing; a condition cannot.** Every condition is true or false, whatever is missing inside it (§4, *Missing values*).
5. **The order of the rows is total.** Every sort ends in `path`, then the task id. Folded groups have neither, so their sort ends in the group keys, which are unique.

## 2. Parameters

| Parameter | Bound to |
|---|---|
| `:p1`, `:p2`, ... | Literals and names from the query. Equal values share one parameter |
| `:today` | The user's **local** date, from the caller. `date('now')` is not used: it is UTC, and it would make tests depend on the clock. Where the system's time zone cannot be read (on Windows, a zone with no IANA mapping), the app uses the UTC day and logs it once |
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

**A note's fields do not include those on its task lines.** A field written on a checkbox item has `fields.on_task = 1` and belongs to the task (FR-STR-04, ADR-0021 Amendment 1). **Every read of `fields` for a note carries `on_task = 0`**, in the main query and in rollups: the pivot, `EXISTS`, `len`, list cells and the count `cN_n`. The condition is a constant of the compiler. In a task's scope, `due`, `owner` and `est` come from the `tasks` columns, and `note.due` is the note's own `due` or missing, never a task's.

**An undeclared field has a value in the column its own literal chose at index time.** The compiler never guesses which. The query says so, in one of these ways:

- A comparison takes the kind of its other side: `rating >= 4` reads `val_num`, so a note with `rating: high` does not match.
- `number(rating)`, `text()`, `date()` and `boolean()` name the column. They select; they do not convert.
- Shown alone, the field shows `val_text`. Sorted alone, it sorts numbers first, then text.
- Anywhere else, `kind-needed` asks for one of the above.

**A rollup's field must have a declared kind**, except under `count`, which counts the linked rows where the field is not missing; for an undeclared field, those that have it. `sum`, `avg`, `min` and `max` over an undeclared or conflicting field are `kind-needed`: there is no literal to choose the column, and a selector cannot be written there. `sum` does not fall back to the number column, because it would leave out a value such as `high` and still show a total that looks complete. The remedies are to declare the field, or, when its types disagree, to name one in the filter: `rollup(out[type = "project"].priority, sum)`. In a folded query the argument is an expression, so `sum(number(rating))` says it.

A comparison between different kinds is `kind-mismatch`. A Text field compared with a value outside its declared `values` warns with `unknown-value` and runs, because looking for such notes is legitimate.

## 4. Values and conditions

| SQ | SQL | Note |
|---|---|---|
| `a = b`, `a != b` | `IS`, `IS NOT` | `status != "done"` keeps a note with no status |
| `a = literal`, in a positive place | `=` | Same rows as `IS`, and it can drive an index |
| `a < b` and the like, `in` | the operator | Missing on either side is false |
| the same under `not`, or as a value | `ifnull(..., 0)` | So `not (due < x)` keeps undated notes, and the cell of a comparison is never blank |
| a Bool field alone, as a condition | `val_bool`, wrapped as above | Missing is not true. As a value it is not wrapped: see *Bool cells* |
| `list has v` | `EXISTS` on `fields`, with `on_task = 0` | A join would multiply the row. On an undeclared field it looks at every occurrence outside task lines |
| `file.tags has #t`, `from #t` | `EXISTS` on body tags or the note's own `tags` field (`on_task = 0`); equal to `t`, or from `t/` up to `t0`. The field is compared `COLLATE NOCASE` with the lower-case parameters, which folds ASCII letters only | `0` is the character after `/`, so the range is exactly the subtags. The body lookup is answered from `ix_links_tag`, the partial index of each note's tags, without visiting a `links` row (ADR-0022 Amendment 5). The tags that one `or` of a `from` joins are looked for together, in one `EXISTS` on body tags and one on the `tags` field, each over all the ranges (NFR-PRF-05, task #349) |
| `folder:"f"` | `path >= 'f/' AND path < 'f0'` | The same device, on the path index. Case-sensitive |
| `date + 7d` | `date(x, '+7 day')` | The modifier is built from the parsed number and bound |
| `date + 1mo`, `1y` | the same with `'floor'` | 31 January plus a month is 28 February. **Needs SQLite 3.46 or later** |
| `date - date` | difference of `julianday(date(x))` | Whole days |
| `a / b` | real division | By zero is missing |
| `links_to(f, t)` | `EXISTS` on `links` by `field_key` and `dst_note` | Frontmatter fields only |

A positive place is a `where` condition reached through `and` and `or` alone. There, SQL cannot tell unknown from false, so the wrapper would change nothing except to hide the index.

### Missing values

Two questions, with separate answers: what a **value** is, and which **rows** a condition keeps.

**The value.** A field the note does not have, or whose text did not coerce, is missing. So is a division by zero, and arithmetic or a function on a missing value, except where the grammar says otherwise (`concat`, and the functions that return a Bool). `coalesce` and `if` return whatever they pick, missing or not. A missing value shows as a blank cell and sorts last. As a `group by` key, in a fold or in a view, all missing values form one group.

**The rows.** A condition is true or false, and only true keeps the row:

| Condition | One side missing | Both missing |
|---|---|---|
| `a = b` | false | **true** |
| `a != b` | true | false |
| `a < b`, `<=`, `>`, `>=` | false | false |
| `a in (...)`, `contains`, `starts_with`, `ends_with` | false | false |
| a Bool value alone | false | |

`not` then swaps true and false; it never sees "unknown". So `archived = false` drops a note with no `archived`, while `not archived` and `archived != true` keep it. `where owner = this.owner` matches the notes with no owner when `this` has none; add `exists(owner)` to exclude them.

**A let changes neither answer.** `let a = archived` holds the value, missing included, and every condition on `a` keeps the rows that the same condition on `archived` keeps. `let b = archived = true` holds the result of a condition, so `b` is false, not missing, where `archived` is missing. `b = false` therefore keeps a row that `a = false` drops: the two lets hold different things, and the comparison rule is the same.

**Bool cells.** A Bool cell is blank exactly when its value is missing. Comparisons, `has`, `in`, `and`, `or`, `not`, `exists`, `links_to` and the text predicates are conditions and are never blank, and neither is a task's `done`. **A Bool field is exempt**: `select archived` is blank where the note has no `archived`, as are `boolean(f)`, a let of either, and `coalesce`, `if`, `min` or `max` when that is what they return. It is not rendered as false (FR-STR-10), because the note does not say `false`: the cell stands for a field that is not there, with `cN_n` = 0 and no `cN_fid` (§6), and a write to it creates the field rather than changing one. A query that wants a false writes `coalesce(archived, false)` or `archived = true`.

**`exists`, `len`, `links_to` and the selectors take a field**, not an attribute or a let. A task's `due`, `owner` and `est` are attributes, so `exists(due)` in a task's scope is `kind-mismatch`. The index stores them as single columns, where a `due` that is not a date, or an `est` that is not a number, is the same as none, so `exists` could not keep its meaning of "has the field, even if unreadable". A comparison that is false on a missing value asks the question that can be answered: `due >= 0001-01-01`, `owner >= ""`, `abs(est) >= 0`. The first is true for a date and for nothing else: `due:: soon`, `due:: true` and `due:: 2026` give the task no `due` (ADR-0021 Amendment 2). Allowing attributes later would change no query that runs today; the corpus (#237) is what would justify it.

### Dates and text

**A Date may carry a time.** `val_date` holds `2026-03-10` or `2026-03-10T09:00` (ADR-0021), and comparison is by that text. The rule this gives: **a bare day is the start of the day.** So for a value of `2026-03-10T09:00`:

| Condition | Result |
|---|---|
| `due <= 2026-03-10`, `due = 2026-03-10` | false |
| `due < 2026-03-11` | true: the way to include the whole day |
| `due + 0d = 2026-03-10` | true: date arithmetic drops the time, at the price of the index |

A midnight written out, `2026-03-10T00:00`, sorts just after the bare day and is not equal to it.

Text comparison is exact. `contains`, `starts_with` and `ends_with`, tags in frontmatter and text sorting ignore case for ASCII letters only, because SQLite's own functions do no more and rule 3 forbids adding one. Tags in the body use `dst_fold` and so fold all of Unicode.

## 5. The seven passes

None of them loops over anything but the query's own text.

**1. Resolve the source.** Rows come from `notes n`, or from `tasks k JOIN notes n`. A sidecar row stands for its asset (ADR-0005): `LEFT JOIN notes a ON a.sidecar_path = n.path` supplies the asset's path, name, size and date, and an asset that has a sidecar is not returned a second time. `notes` selects every Markdown file, sidecars included; `assets` selects every binary; type, tag, folder and link sources select both, except that only a Markdown file has a type or a tag. A tag anywhere in the body, on a task line too, is the note's, so `tasks in #t` gives every task of a tagged note; a `tags` *field* on a task line is not (section 3). `not` is the complement: `not #t` also gives untagged notes and assets with no sidecar. The fields are the sidecar's, and so are the bytes a write would patch.

**2. Collect the referenced field keys**, once each, per row source. The main query and each rollup have their own set.

**3. Plan one `LEFT JOIN` per key** (ADR-0003).

```sql
LEFT JOIN fields f1 ON f1.note_id = n.id AND f1.key = :p1
  AND f1.id = (SELECT min(x.id) FROM fields x
               WHERE x.note_id = n.id AND x.key = :p1 AND x.on_task = 0)
```

**The last condition is required.** A scalar key can occur twice in a note, in frontmatter and again in the body, and joining on the key alone would return the note twice. The lowest `fields.id` with `on_task = 0` governs (ADR-0021): rows are inserted frontmatter first, then in body order. `on_task` is tested inside the subquery; tested outside, a task's row that came first would hide the note's own. The key is repeated in the join so that SQLite may start from `ix_fields_key_date`, `_num` or `_text` when a condition is selective. A `List` field is never joined.

**4. Lower rollups.** `out` reads `links` by `src_note`, and maps a linked asset to its sidecar. `in` reads by `dst_note`, for the row or its asset. There are three forms, and pass 5 says which rollups run before the limit:

| Rollup | Form |
|---|---|
| An unfiltered `count`, before or after the limit | A count over `links` alone |
| Any other, before the limit | The grouped pass |
| Any other, after the limit | A correlated scalar subquery |

The correlated subquery is the meaning of a rollup. The other two forms return its rows, in its order, and the differential tests hold them to it, reals bit for bit.

```sql
(SELECT total(...) FROM notes t [JOIN tasks tk ON tk.note_id = t.id] [the joins of pass 3 for t]
 WHERE t.id IN (SELECT <linked note> FROM links l ... WHERE l.src_note = base.note_id)
   AND t.id <> base.note_id AND <filter>)
```

`IN` counts a note linked three times once. The row itself is not its own neighbour. Over nothing, `sum` and `count` are 0, and `min`, `max` and `avg` are missing.

**An unfiltered `count` reads `links` alone** (ADR-0022 Amendment 2). `rollup(in, count)` and `rollup(out, count)`, with no field, filter or tasks, give the same number without looking any neighbour up: `src_note` and a non-NULL `dst_note` are foreign keys, so each names a note.

```sql
-- in: b1 is the row, b2 its asset or NULL
(SELECT count(DISTINCT l.src_note) FROM links l
  WHERE l.dst_note IN (s.b1, s.b2) AND l.src_note <> s.b1)
-- out: sd is the first CTE, written once, and only if such a count or a grouped `out` rollup is read
sd AS MATERIALIZED (SELECT d.id AS asset, sc.id AS sidecar
  FROM notes d JOIN notes sc ON sc.path = d.sidecar_path WHERE d.sidecar_path IS NOT NULL)
(SELECT count(DISTINCT coalesce((SELECT sd.sidecar FROM sd WHERE sd.asset = l.dst_note), l.dst_note))
   FROM links l WHERE l.src_note = s.b1 AND l.dst_note IS NOT NULL
    AND coalesce((SELECT sd.sidecar FROM sd WHERE sd.asset = l.dst_note), l.dst_note) <> s.b1)
```

**A rollup that decides the rows is computed in one grouped pass** (ADR-0022 Amendment 3). It reads each linked note once, where the subquery reads it once for each link. A rollup reads no let, so these all run over `base`, in CTEs ahead of the lets:

```sql
nbo AS MATERIALIZED (              -- each (row, neighbour) once; one per direction, shared
  SELECT DISTINCT s.note_id,
         coalesce((SELECT sd.sidecar FROM sd WHERE sd.asset = l.dst_note), l.dst_note) AS other
  FROM base AS s CROSS JOIN links l ON l.src_note = s.note_id WHERE l.dst_note IS NOT NULL),
nv1 AS MATERIALIZED (              -- each distinct neighbour is read once
  SELECT t.id AS other, <conditions on joined fields> AS keep, r1f1.val_num AS v
  FROM (SELECT other AS id FROM nbo GROUP BY other) AS t   -- in id order
  CROSS JOIN fields r1f1 ON ...    -- the value's own field, first
  LEFT JOIN fields r1f2 ON ...     -- every other joined field
  WHERE <the other conditions> AND r1f1.val_num IS NOT NULL),   -- see below
rv1 AS MATERIALIZED (
  SELECT nb.note_id, total(nv.v ORDER BY nv.other) AS v
  FROM nbo AS nb CROSS JOIN nv1 AS nv ON nv.other = nb.other
  WHERE nb.other <> nb.note_id AND nv.keep GROUP BY nb.note_id)
-- the let, in l1: ifnull((SELECT v FROM rv1 WHERE rv1.note_id = s.note_id), 0.0)
```

- `nbi` is the `in` side: `links l ON l.dst_note IN (s.note_id, <the row's asset>)`, taking `l.src_note`.
- A rollup over tasks joins `tasks` in `nv`, one row for each task, and orders by `other`, then the task's id.
- `notes` is joined in `nv` only where the field or filter reads an attribute of the note, and the asset only where it reads one of the asset.
- **The neighbours are read in id order** (`GROUP BY other`), so that the rows of one page are read together (ADR-0022 Amendment 4 decision 2). Only the speed depends on it.
- `total` and `avg` add in the order the subquery does, so their last digits are the same.
- A neighbour that lacks the value is dropped in `nv`; one that the filter refuses is left out in `rv`. A `count` that names no field keeps every neighbour with a true filter and counts rows.
- **The value's field is joined by `CROSS JOIN`, ahead of the other joins**, with `<value> IS NOT NULL` in `nv`'s `WHERE` (Amendment 4 decision 5). `CROSS JOIN` fixes the order, so the neighbours lead. A value read from a task or a note attribute has no join of its own and needs only the condition. The filter's fields stay `LEFT JOIN`, because a missing field can satisfy a filter.
- **The filter is split at its top-level `and`.** A condition that reads no joined field (on the note, the asset or the task, or by a subquery of its own) goes in `nv`'s `WHERE`, so that only the neighbours it keeps are joined. Without this a selective `in` sum read 56 ms p50 over one folder against 24 correlated.
- **No other condition on a joined field goes there.** It lets SQLite start from a value index and read every row of that key in the vault. That made a bound `in` sum slower than the subquery: 92 to 164 ms p50 over one folder, 0.5 to 42 ms over a five-note source.
- Over nothing, the let reads 0 for `sum` and `count` and is missing for `min`, `max` and `avg`.
- In `from tasks`, `nb` starts from the distinct notes of the rows.

It is still one statement (ADR-0010), and the query's text alone decides its shape.

**5. Bind lets in CTEs.** `base` holds the source, the pivots and every `where` that uses no let. A let that uses only fields goes in `l1`; one that uses a let of `l1` goes in `l2`, and so on, so each is computed once. A condition on a let applies at the next level up. So a rollup runs only for rows that passed the plain conditions.

**A let used only by `select` is computed after the limit.** If no `where`, `sort`, `on` or `group by` needs it, directly or through another let, it cannot affect which rows are returned. The compiler then sorts and limits in a CTE `pg`, computes these lets over it in `d1`, `d2`, ..., and sorts again. So a rollup that is only shown runs for the rows shown, not for the whole source. In a folded query every let that a clause reads is computed first.

**A let that no clause reads is not computed**, directly or through another let. It is typechecked, but the statement has nothing for it, and the plan has neither its rollup nor its probes.

**A field that is only shown is joined after the limit** (NFR-PRF-05, ADR-0022 Amendment 2). Each field is taken by itself. One that a `where`, `sort`, view `group by` or `on` reads, directly or through a let, is joined in `base`. Any other is joined on the page: `pg` sorts and limits, and `pv` then makes those joins for its rows, on `note_id`. `d1` and the final `SELECT` read `pv`. The rows and their order are those of the statement that joins every field first. A folded query is never paged: every field it reads is joined early. Without a field to defer there is no `pv`.

**In `from tasks`, the early fields of the task's note are joined once for each note**, not once for each of its tasks: a CTE `nf` joins them over the distinct `note_id` of `tasks` (only the tasks that pass every `where` condition that `and` joins at the top and that reads task attributes and values alone, so `not done` keeps the open ones; a condition on the note, a let or an `or` across task and note is not asked there, and a `where` that reads a let anywhere gives `nf` none of its conditions, not even `not done`), and `base` joins `nf` and applies every condition. A folded query joins them per task. `base` then reads `nf` first (`nf CROSS JOIN notes CROSS JOIN tasks`), so a note and its sidecar are looked up once for the note (NFR-PRF-05, task #338). The rows are those of the other order.

The CTEs are `MATERIALIZED`, because otherwise SQLite may copy a rollup into each place that names it. The exception is a `base` that joins `nf` when no rollup is computed in the grouped pass: it is `NOT MATERIALIZED` (the grouped pass reads `base` at least twice; ADR-0022 Amendment 6). It holds no rollup and the next stage alone reads it, and copying out a row for every task costs more than the sort.

**6. Choose the value column** from the kind (§3).

**7. Emit.** The final `SELECT` takes the last CTE and adds the provenance columns (§6), the list values, the order and the limit. Lists are sent as `json_group_array`. This is a transport format for one cell; ADR-0003's objection to JSON was to storing and filtering on it.

- A `group by` clause becomes `GROUP BY`. Select and sort may then use only the keys and aggregates; anything else is `not-grouped`. **So is leaving out `select`**, whatever the keys are: the default column below is one per row and a fold has no rows, and showing the keys instead would be a second default that the grammar does not state. The error points at the first key. Write `group by owner select owner`.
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
| `cN_n` | How many rows the key has in this note, with `on_task = 0` |

A cell's anchor is (`note_id`, `cN_fid`, `base_hash`). The column description says whether a column has one, so a view need not infer it:

| Cell | Editable |
|---|---|
| Field with `cN_n` = 1 | Yes, by its field id |
| Field with `cN_n` = 0 | Only by creating it (FR-VIW-08), if the row's type declares it |
| Field with `cN_n` > 1 | No. Editing the first of several would be a guess |
| List, attribute, let, rollup, or anything after a `group by` clause | No anchor |
| A task's `due`, `owner` or `est` | No anchor |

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

It compiles to the following. It was run on the fixture, before the `on_task` conditions were added (task #245), and returns the rows in conformance.md §3.1, case `reference`. Aliases are renumbered and repeated columns are cut for reading.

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
    AND f1.id = (SELECT min(x.id) FROM fields x
                 WHERE x.note_id = n.id AND x.key = :p2 AND x.on_task = 0)
  LEFT JOIN fields f2 ON ...
  LEFT JOIN fields f3 ON ...
  WHERE n.type = :p1
    AND NOT (n.kind = 'asset' AND n.sidecar_path IS NOT NULL)
    AND f1.val_text IS NOT :p3
    AND EXISTS (SELECT 1 FROM fields x
                WHERE x.note_id = n.id AND x.key = :p4 AND x.val_text = :p5
                  AND x.on_task = 0)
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
       (SELECT count(*) FROM fields x
        WHERE x.note_id = l2.note_id AND x.key = :p2 AND x.on_task = 0) AS c2_n,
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
| `source_rows` | How to count the notes the source selects (§8 below) |
| `early_pivots`, `late_pivots` | Field joins before and after the limit (§5 pass 5) |
| `per_note` | The early joins are made once for each note with tasks |
| `probes` | `EXISTS`, `len`, per-cell counts and list cells (`file.tags` counts two), E |
| `rollups` | For each: direction, whether it reads tasks, its own pivots, which of the three forms of §5 pass 4 it takes (`links_only`, `grouped`), and whether it runs before or after the limit |
| `stages` | Let levels |
| `row_cap` | The bound of `:cap` |
| `deps` | What the kinds were taken from (below) |

serat-index adds an estimate from the row counts of its tables, counted once and kept until the next `index.changed`: S, the rows the source selects, and D, the mean number of links per note. S is the tasks for `from tasks`. Otherwise it is at most every note: the notes of the type for `type:`; for a folder, one range count on the path index; for `backlinks` or `outlinks`, the links to or from the anchor note, counted on a link index; the smallest of the sides of an `and`, the sum of the sides of an `or`; and every note for a tag, a `not`, `notes` or `assets` (#301). The folder and link counts run in the query's own snapshot, before the statement, at a cost proportional to the rows counted and under 1 ms on the 20k vault. The work is then at most about

    S x (1 + E)  +  J x 2P_early  +  Q x 2P_late  +  sum over rollups of R x (1 + D x (3 + 2 x pivots of the rollup + T))

index lookups. A tag counts two probes for each row, one seek in `ix_links_tag` and one in `ix_fields_note_key` (ADR-0022 Amendment 5); tags looked for together still count two each, an upper bound. Here Q is `row_cap` (at most S), J is S, or with `per_note` the smaller of S and the number of notes, and R is S for a rollup that runs before the limit and `row_cap` for one that runs after. T is the mean number of tasks per note, rounded up as D is, and counts only for a rollup that reads tasks. A rollup that reads `links` alone costs `R x (1 + D)`. A grouped rollup is priced as the correlated form, though it reads each linked note once: ADR-0022 Amendment 3 keeps the price, so that the exemption line does not move with the lowering, and task #333 replaces `S x D` by the source's real links. E stays at S even in a paged statement, where the per-cell counts and list cells run only for the page: an upper bound. Nothing in it depends on the data except S, D and T, because the grammar has no recursion and a rollup is one hop. It is an estimate and not a promise: D is a mean, and a hub note exceeds it. The inspector shows the plan, the estimate and the real statement. Queries run on the read-only pool, never on the writer or the editor's path (ADR-0001, design goal 2).

**`deps`.** ADR-0021 has the executor compare the `spec_hash` of each type the query consulted. An untyped source consults every type: a new type that declares `rating` changes the kind of `rating`. So `deps` also lists each field looked up on an untyped source, with the kind found (or undeclared, or conflicting), and the executor compares those too. It also refuses a query that consulted a type listed in `types_stale`, whose rows are still being re-coerced; on an untyped source, any row there refuses it (ADR-0021 Amendment 1 §4).

**Over budget: warn, then refuse.** Above 200,000 estimated lookups, about the 100 ms of NFR-PRF-05, serat-index adds the warning `expensive` and the query still runs. Above 5,000,000 it does not run the query, and the answer is `expensive` with the estimate: several seconds is not something to find out by waiting (design goal 4). The estimate accompanies both the warning and the refusal. Both figures are constants of serat-index (`WARN_WORK`, `REFUSE_WORK`). product-analyst records the two tiers in the PRD (#279).

**Limits.** Beyond any of these the query is refused with `too-large`, so a user never meets SQLite's own error:

| Limit | Value | Why |
|---|---|---|
| Query text | 16 KiB | Chosen |
| Distinct field keys in one row source | 40 | SQLite joins at most 64 tables; 63 keys failed. In the main query only the fields the statement reads count, so not those of a let no clause reads (§5 pass 5). A rollup's fields count whether or not its let is read |
| Columns in `select` | 100 | Each takes up to four result columns, and SQLite allows 2,000; 510 failed |
| Keys in `group by`, keys in `sort` | 16 each | Chosen |
| Rollups; lets | 8; 32 | Chosen |
| Nesting of calls, parentheses, `not` and unary `-` | 64 | A level can become five in SQL |
| Operands in one flat chain | 200 | SQLite's expression depth is 1,000, and a chain of n operands is n deep; 1,000 failed. Applies to `and`, `or`, `+ -`, `* /` and `concat`. The source and all `where` conditions count together, because they become one `AND` |
| Depth of the parsed tree | 400 | Long chains nested in one another can stay inside every limit above; this one bounds each later pass and SQLite's own depth. A name or literal is 1 deep. A call, `not`, unary `-`, comparison, `has` or `in` adds 1 to its deepest operand; a chain of n operands adds n. Parentheses add nothing |
| Emitted SQL | 256 KiB, checked while it is built | `starts_with` and `ends_with` repeat their arguments, so nesting them multiplies: 20 levels gave 3.3 MiB |

The failures were observed on SQLite 3.55.0 with default limits; queries of 200 operands, 100 columns and 64 levels ran.

### Measured, indicative only

A synthetic index: 20,000 notes (700 projects, 4,000 task notes), 80,000 tasks, 220,000 links. SQLite 3.55.0 through the Python driver, warm cache, dev container, 25 runs each. **Not gate numbers**; TC-036 produces those on the benchmark vault (NFR-PRF-05: 500 rows, p95 under 100 ms).

| Query | Rows | p50 ms | p95 ms |
|---|---|---|---|
| reference | 274 | 13.6 | 14.9 |
| typed, 3 fields, 500 rows | 500 | 4.3 | 5.2 |
| typed, 20 pivots, 500 rows | 500 | 13.1 | 14.9 |
| range on typed Date | 492 | 9.6 | 10.8 |
| untyped, all notes, 3 fields | 500 | 72.7 | 78.0 |
| tag | 500 | 57.9 | 63.7 |
| folder | 500 | 3.3 | 3.6 |
| open tasks | 500 | 36.2 | 39.0 |
| rollup, 700 projects | 500 | 27.2 | 27.7 |
| rollup over all notes | 500 | 587.9 | 685.4 |
| rollup over all notes, only shown | 500 | 28.9 | 36.2 |
| fold | 30 | 30.4 | 38.5 |

- A date range on an untyped source starts from `ix_fields_key_date`, which is FR-STR-05's indexed range scan. With `from type:x`, the planner started from `ix_notes_type` instead.
- **A rollup over every note is far outside the budget.** It is legal, it is predictable from the plan (S is the whole vault), and it does not block typing. It warns, by the rule above. The remedy in the query is a narrower source, or not sorting by the rollup: the same rollup only shown runs after the limit and is within the budget.

## 9. Diagnostics

Each has a code, a byte range in the query text and a message. An error stops the compile and nothing runs (FR-STR-07). The first syntax error is the only one reported; kind errors may be reported together.

| Code | Raised when |
|---|---|
| `lex-error`, `syntax-error` | No token, or no production, fits |
| `bad-date` | A date literal is not a calendar day |
| `unknown-type`, `unknown-field`, `unknown-function` | The name does not exist there |
| `unknown-value` | A task `status` other than open or done. As a warning, a value outside a field's `values` |
| `kind-mismatch` | §3. Also an attribute or a let where a function needs a field (§4) |
| `kind-needed` | §3. Also `sum`, `avg`, `min` or `max` of a rollup over a field with no declared kind |
| `wrong-arity` | A function has the wrong number of arguments |
| `let-before-definition`, `duplicate-name` | A let is used above its line, or takes a name in use |
| `not-grouped` | A plain field after `group by`, a `group by` without `select`, or an aggregate without a `group by` |
| `empty-source` | An `and` in the source joins types that exclude each other. It points at the `type:` that conflicts with what stands before it |
| `no-this` | `this` where no note holds the query |
| `too-large` | §8 |
| `types-updating` | A type the query consulted is listed in `types_stale` (§8, `deps`). It points at the `type:`, or at the first field looked up on an untyped source. A query on an untyped source that looks up no field consults no type and runs. Retryable |

Warnings: `undeclared-field`, `kind-conflict`, `unknown-value`, and, from serat-index, `unresolved-link` and `expensive`.
