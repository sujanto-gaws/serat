# ADR-0021: Type notes are ordinary notes; the registry is a cache

**Status:** proposed (task #232; implemented by task #240, whose readings are Amendment 1 §6) · **Date:** 2026-12-25 · **Serves:** FR-STR-01, FR-STR-02, FR-STR-04, FR-STR-05, FR-STR-07, US-09, US-10
**Honours:** C-01 (plain Markdown), C-02 (the index is disposable), C-03 and ADR-0010 (one statement per query), ADR-0001 (one writer, never a parser), ADR-0002 (rebuild, no migration), ADR-0003 (field pivot), ADR-0020 (the commit observer announces)
**Source:** P2 plan workstream A.1 (`docs/01-planning/plan-p2-structure.md` §4, §7). The DDL is in architecture.md §4.6; `schema/001_init.sql` has held it since task #240.

## Context

P2 needs declared types: the SQ typechecker (FR-STR-07), typed columns (FR-STR-05) and field completion (FR-EDT-05) all read them. The format is written into users' vaults, so it is the expensive part to change later. These facts in the tree constrain it:

1. The frontmatter reader (`crates/serat-parse/src/frontmatter.rs`) reads flat scalars and one level of list. It refuses a list of maps whole, so a type note's `fields:` yields no rows today.
2. The benchmark vault already contains twelve type notes, `_types/Project.md` and so on, with `type: type`, `kind: schema`, and `fields:` as a list of `name`/`type` maps. The notes they describe say `type: project`, in lower case (`bench/vaultgen/src/note.rs`, `plan.rs`).
3. `type` values compare exactly (architecture §4.5, R3), because a case-insensitive comparison cannot use `ix_notes_type`.
4. `fields.val_text` does not hold what the author wrote for a number: `007` is inferred as a number and stored as `7`. A later declaration of `text` could not recover it from the index.
5. Two producers, the save path and the watcher's reconciler, parse concurrently and submit to one writer.

## Options considered

**Format of the field list**

1. **A YAML list of flat maps under `fields:`.** Chosen. It is ordinary YAML, and it is what the benchmark vault already holds.
2. A list of strings such as `"due: date required"`. Rejected: the existing reader would accept it, but it is a private mini-language inside a string (C-01).
3. A Markdown table or `key:: value` lines in the body. Rejected: declarations would mix with the documentation the body is for, and with inline fields.
4. A schema file such as `.serat/types.toml`. Rejected: it breaks C-02 inside `.serat/`, and FR-STR-01 requires a Markdown note.

**Where coercion runs**

1. **On the index writer, from its own registry.** Chosen.
2. On the producer, before the submit. Rejected: a note parsed against the old declaration can commit after the new one, and nothing would correct its rows. The writer's order makes that impossible.
3. At query time, by casting `val_text`. Rejected: it cannot use the typed indexes (FR-STR-05).

**How rows follow a changed declaration**

1. **Re-coerce the affected rows in the transaction that changes the declaration.** Chosen.
2. Re-read and re-parse every note of the type. Rejected: it reads files to learn what the index can hold, and readers would see new declarations over old rows while it runs.
3. Mark the type stale and refuse its queries while the writer re-coerces in several short transactions, with saves served between them. Kept as the fallback if measurement rejects option 1 (*Tested against*).

## Decision

### 1. The type note

A type note is a Markdown note whose frontmatter has `type: type`. Its location is free; `_types/` is a convention. The body is documentation and is not interpreted.

```yaml
---
type: type
name: project
fields:
  - name: status
    type: text
    required: true
    values: [active, waiting, done]
    default: active
  - name: due
    type: date
  - name: est
    type: number
  - name: tags
    type: list
---
```

| Key | Meaning |
|---|---|
| `name` (note level) | The type name, taken verbatim. If absent, the name is `serat_core::fold_case` of the file stem, so `Project.md` declares `project`. `type` is reserved: such a note is stored and never active (Amendment 1 §6). |
| `fields` | Required, may be `[]`. **List order is the field order** used by FR-VIW-08 and by completion; there is no `order` key. |
| `name` (entry) | Required. Same character set as a frontmatter key. Compared exactly. `type` cannot be declared. A name that is not also an inline key (ASCII letters, digits, `_`, `-`, starting with a letter or `_`) is valid but **frontmatter only**; see below. |
| `type` (entry) | `text`, `number`, `date`, `boolean` or `list`. Default `text`. |
| `items` | For `list` only: the scalar kind of each item. Default `text`. |
| `required` | `true` or `false`. Default `false`. |
| `values` | The enumeration. Each value must coerce to the field's kind (to `items` for a list). Compared exactly. |
| `default` | Must coerce, and must be in `values` if that is given. **Used only when Serat creates the field** (FR-VIW-08, FR-LNS-08). It is never written to the index: a note without the field has no value. |

- Entries are flat maps in a block list. `values` and a list's `default` may be a flow or a block list, because Obsidian's property editor rewrites one as the other. serat-parse gets a scanner for this shape alone, used only on notes with `type: type`; no YAML dependency is added.
- **An entry with anything invalid in it is refused whole and reported; the other entries stand.** An unknown entry key is reported and ignored. A duplicate field name keeps the first entry. If `fields` is missing or is not a list of maps, the note declares nothing.
- **A frontmatter-only field**, such as `échéance`, matches in frontmatter. `échéance:: 2026-01-01` in a body is not an inline field to the parser, so it stays prose: no row, and a required field still counts as missing. The type note carries a notice saying so, and body completion (FR-EDT-05) does not offer the name. Widening the inline key set is part of the question in decision 4.
- **No last-good declaration is kept.** The files on disk could not reproduce it (C-02), and a rebuild would give a different answer from the running index.
- If several notes declare one name, the lowest path in byte order is active and the others are reported. The rule depends on the set of notes, not on arrival order.

### 2. Binding a note to a type

A note's type is its frontmatter `type` scalar, compared **exactly** with the active type names. An inline `type::` does not bind. Folder rules are P3 and will apply only where the frontmatter is silent. A name with no active declaration is not an error in the note: its fields are inferred, as in P1. A near miss that differs only in case is reported. A sidecar binds by its own frontmatter (ADR-0005).

### 3. The registry is a cache

- serat-parse turns a type note into a declaration (`ParsedNote`). serat-core holds the types, the validation, the coercion function and the `SchemaProvider` trait, all without I/O. serat-index holds the `types` table and the writer's in-memory copy of its active rows.
- **There is no separate reload.** The commit that indexes a type note is the reload, on the save path and the watcher path alike. In one transaction the writer replaces the `types` row, recomputes which declaration is active for each affected name, and re-coerces the rows of notes of that type for each field whose coercion changed: its `type`, its `items`, or whether it is declared at all. A change to `required`, `values`, `default` or the order rewrites no field row. Deleting or renaming a type note takes the same route.
- **Within a batch, later operations see earlier declarations.** One transaction carries up to 512 operations (`BATCH_SIZE`, `crates/serat-index/src/writer.rs`). The writer applies them against a working copy of the registry local to that transaction: an operation that changes a declaration updates the working copy, and every later operation in the batch coerces with it. On commit the working copy becomes the writer's copy; on rollback it is discarded. If the writer's copy were updated only at commit, a note after its type note in one batch would keep the old coercion, and the index would differ from a rebuild (C-02).
- **#240 owes a same-batch test**, `a_note_after_its_type_note_in_one_batch_uses_the_new_declaration`: hold the writer, queue a type-note change and then a note of that type, commit them as one batch, and compare the rows with a full rebuild. It covers the reverse order too, and a rolled-back batch, after which the next note must coerce with the old declaration.
- A full rebuild loads all notes with inferred values, then runs one coercion pass before the index is marked ready. The result must equal the incremental one.
- Readers take the registry from `types` in their own read snapshot. The commit observer's `index.changed` tells views and completion to re-read it (ADR-0020). FR-STR-02's one second runs from the note's change on disk to that commit.

### 4. Coercion

Coercion reads the **literal as written**, with quotes removed, never the inferred value. Two changes make that possible: `val_text` always holds the literal, and a new column `fields.lit_kind` holds the kind the parser inferred. A removed declaration can then be undone from the index alone (how: Amendment 1 §3), including for a quoted `"2026"`, which a list item reads as text.

| Declared | Accepted | Column set besides `val_text` |
|---|---|---|
| `text` | Everything | none |
| `number` | A finite decimal; `nan` and `inf` are refused | `val_num` |
| `date` | A real calendar date `YYYY-MM-DD`, optionally with `T` or a space and `HH:MM[:SS[.fff]]`; stored with `T`. A fraction is **exactly three digits**: `.5` and `.123456` are refused | `val_date` |
| `boolean` | `true` or `false`, any case | `val_bool` |
| `list` | Each item by `items`; a scalar is a list of one | per item |

A UTC offset or `Z` on a date is refused, because `val_date` relies on lexical order and mixed offsets would sort wrongly. Accepting them later is additive.

**A value that does not coerce is indexed as text and reported, never dropped.** Its row keeps the literal in `val_text` and leaves every typed column NULL. It stays searchable, and a range predicate cannot match it.

Violations are derived at read time from `types` and `fields`; there is no violations table. Each names the note and the field (FR-STR-01):

- **not coercible**: the declared kind's column is NULL on a row that exists;
- **missing**: a required field has no row;
- **not in `values`**: the literal is outside the enumeration;
- **several values**: a scalar field has more than one row, from a list or from repeated keys.

For *several values* the governing row is the one with the lowest `fields.id` **among the rows that belong to the note**; a field on a task line does not (Amendment 1 §1). Rows are inserted frontmatter first, then in body order. The SQ lowering must join that row only, or the pivot of ADR-0003 multiplies the note (obligation on #233). Fields a type does not declare are inferred and are not violations.

**`tasks.due`, `tasks.owner` and `tasks.est` do not follow declarations.** They stay a fixed roll-up of the task block's inline fields, computed from the inferred value as `task_rollup` (`crates/serat-index/src/apply.rs`) does today, and re-coercion never updates them. A task query spans notes of every type, and `ix_tasks_open` needs `due` to mean one thing across the vault. A type that declares `due` as `text` therefore changes that note's `fields` rows and not its tasks. Because the roll-up does not depend on the registry, a type edit cannot leave it stale. **Amendment 2 narrows `due` to dates.** This answers the question the `tasks` comment in `schema/001_init.sql` left to P2; #240 updates that comment.

**Which body positions count as an inline field** is ruled by FR-STR-04 (PRD v1.16). The exact grammar is in Amendment 1 §2.

### 5. A query compiled against a stale registry never runs

A compiled query carries the name and `spec_hash` of every type it consulted, with "not declared" as a possible value. The executor compares them with `types` **inside the read snapshot that will run the statement**. On a difference it refuses. The caller then typechecks and compiles again against that snapshot's registry:

- if the query no longer typechecks, the user gets the FR-STR-07 diagnostic at the offending token;
- if it does, the new statement runs. The old one never does, because a kind change selects a different column.

One retry is allowed; a second refusal is returned as retryable. The comparison is a fixed statement of the executor, not part of the compiled query, so ADR-0010's one statement holds. Comparing hashes per type, not one registry counter, means an edit to an unrelated type refuses nothing.

## Consequences

Positive: types travel with the vault, in git and in Obsidian. Deleting `.serat/` loses nothing. The index never pairs a new declaration with rows coerced under the old one, because both change in one commit.

Negative:

- `INDEX_VERSION` goes from 13 to 14, so every index is rebuilt once.
- `val_text` for numbers and booleans changes from a normalised form to the literal, so the property lookup `[est:3]` no longer finds `3.0`.
- A type edit holds the writer while it re-coerces, and a save queued behind it waits.
- A half-typed type note that is saved makes its queries fail until it is fixed. That is loud, which is preferred to answering from a declaration that is no longer on disk.

Risks, both from plan §7 and proposed for the risk register (the lead allocates the IDs):

- **Type registry reload races the indexer.** Closed by design in decisions 3 to 5: one writer orders declarations and rows, and the snapshot check stops a stale query. What remains is implementation error, so #240 owes a test that changes a declaration between compile and execute.
- **Dataview expressiveness gap.** This format has no link kind and no computed fields. A link is `text` whose `[[target]]` is in `links`, which is what rollups read. If the Dataview corpus (#237) needs a link kind, adding one is additive.

## Objections recorded

None yet. No teammate was consulted while this was written; it is proposed on that basis. Questions for the reviewers:

- **rust-core-dev:** is re-coercion inside the writer's transaction acceptable next to NFR-PRF-03, and is the cost of carrying the literal on every field value acceptable to NFR-PRF-04?
- **test-engineer:** can the rebuild-equals-incremental property be tested over sequences of type-note edits, renames and deletions?

## Tested against

- **The benchmark vault's twelve type notes, by reading the generator, not by running a parser.** They are valid as they stand, so the vault's bytes do not change. They settled the entry key `type`, the file-stem default and the case fold. Their `kind: schema` line is an ordinary property.
- **The DDL of architecture §4.6, applied to a copy of `schema/001_init.sql` in SQLite 3.55.0.** It loads, and the constraints refuse a second active declaration, an active refused note and an extraction outcome without its provenance.
- **Re-coercion cost, indicative only.** A synthetic index of 20,000 notes and 100,000 field rows, Python driver, dev container, 9 runs: 17 ms median for one field over 5,000 notes, 37 ms over 9,000 notes, 166 ms for five fields over 9,000 notes. This is inside FR-STR-02's second, but the last figure is above the 50 ms of NFR-PRF-03 for a save queued behind it. It is not a gate number. #240 measures it in the real writer on the benchmark vault, for one changed field and for all fields of the largest type. **The fallback in *Options considered* applies if either limit is missed:** the type edit takes more than FR-STR-02's one second, or a save queued directly behind it exceeds NFR-PRF-03's 50 ms. The 166 ms figure suggests that the second limit is the one at risk.
- **Not tested:** a real user's type notes, and a type note rewritten by Obsidian's property editor. test-engineer should add the second to the compatibility corpus.

## Amendment 1 (2026-12-25, task #245): task-line fields, the inline grammar, dates, and the stale mark

**Status:** proposed, with the ADR it amends · **Serves:** FR-STR-01, FR-STR-03, FR-STR-04, FR-STR-05, US-09, US-10 · **Honours:** C-01, C-02, C-04, ADR-0002, ADR-0008
**Source:** rust-core-dev's implementability review, and the product rulings of PRD v1.16 (task #236).

Nothing above is reversed. This closes what #240 could not implement without guessing. Everything here ships under the same `INDEX_VERSION` 14.

### 1. A field on a task line belongs to the task

FR-STR-04 rules that such a field gives the note no value. The index must therefore tell the two apart.

**Definition.** A field is on a task when the innermost list item that contains it is a checkbox item.

| Where the field is | Belongs to |
|---|---|
| On the checkbox line: `- [ ] ship [due:: 2026-01-09]` | the task |
| On a continuation line, indented or not, such as conformance's `est:: 6` under `- [ ] Draft` | the task. Markdown makes it part of the same item |
| In a later paragraph or a quote inside the same item | the task |
| On a plain child bullet: `  - due:: 2026-01-09` under a task | **the note**. The bullet is a block of its own and is not a checkbox line |
| On a child checkbox | the child task only |
| On a checkbox under a plain bullet | that checkbox's task |
| On a checkbox inside a quote or callout, including a quote inside a task's own item | no note value. Such a checkbox has no `tasks` row, so the field is found by search only. It does not roll up into the enclosing task either |

**Storage.** serat-parse sets a flag on the field, and the index stores it as `fields.on_task`. Deriving it from `blocks.kind = 'task'` was rejected: it costs a join in every pivot, and it is wrong for the checkbox in a quote.

**What reads such rows.** Every read of a note's own value has `on_task = 0`:

| Excluded | Kept |
|---|---|
| The governing row and the pivot | The roll-up into `tasks.due`, `tasks.owner` and `tasks.est` |
| The count of repeated keys, `cN_n` | Full-text search, which reads the block's text |
| `list has`, list cells, and the `tags` field behind `file.tags` | |
| Violations: not coercible, missing, not in `values`, several values | |
| Coercion and re-coercion: the row keeps its inferred value | |

A required `due` that a note has only on a task line is therefore reported as missing.

**The roll-up takes the first occurrence in the file**, as the governing row does. The shipped `task_rollup` takes the last. Bracketed fields make two on one line easy to write, so #240 changes it.

**Rows are inserted in byte order within the body**, so that "lowest id" means "first in the file" when items nest. Each occurrence gives one field, attached to its innermost block. An item's byte range includes its children, so a scan of each block's whole range would find an indented child's field twice.

### 2. The inline-field grammar

`key` is as in decision 1: ASCII letters, digits, `_`, `-`, starting with a letter or `_`. `::` follows it directly.

- **Line form:** `key:: value`, after indentation and at most one list marker with its checkbox. The value runs to the end of the line, or to the first bracketed field on it, and never includes a trailing block reference (` ^id`).
- **Bracketed form:** `[key:: value]` or `(key:: value)`, anywhere in a line. The key directly follows the opening bracket. The value runs to the matching closer **on the same line**. Brackets of the same kind inside the value are counted, so they must balance. A bracket after a backslash or inside a code span is not counted.

Values are trimmed. An empty value gives no field. **A value that is wholly inside one pair of matching quotes, with no such quote within, loses them and is inferred as text, as in frontmatter.** So `due:: "2026-01-09"` stores `2026-01-09` with `lit_kind` `text`, and a declared `date` accepts it. The shipped parser keeps the quotes. The value's byte range still includes them. Rules for the hard cases:

1. **Fields never overlap or nest.** The scan goes left to right and resumes after the closer of an accepted field. After a refused opener it resumes at the next character.
2. **An occurrence inside a link, an image or a wikilink is not a field.** The reverse is allowed: a value may contain links.
3. **A bracketed field inside a line field ends the line field's value.** Both are fields, with separate byte ranges, so patching one cannot change the other (C-04). Text after the bracketed field belongs to neither.
4. **A value that starts with `[[` is text**, never a flow list. The shipped `infer_value` reads `owner:: [[Ann]]` as a list holding `[Ann]`, which loses the link.
5. **Nothing inside code or raw HTML is a field**: code spans, fenced and indented code blocks, HTML blocks, and inline HTML tags. This holds at every depth, including code inside a list item or a quote, which the shipped exclusion list misses.

| Line | Fields |
|---|---|
| `ship [due:: 2026-01-09] with (owner:: Ana)` | `due` = `2026-01-09`, `owner` = `Ana` |
| `[owner:: [[Ann]]]` | `owner` = `[[Ann]]`, text |
| `[owner:: [Ann](people/ann.md)]` | `owner` = `[Ann](people/ann.md)` |
| `(note:: f(x) holds)` | `note` = `f(x) holds` |
| `[lens:: [pm, eng]]` | `lens` = a list of `pm` and `eng` |
| `[a:: [b:: c]]` | `a` only |
| `[a:: b](url)` | none: a Markdown link |
| `[[a:: b]]` | none: a wikilink |
| `[a:: b` | none: no closer on the line |
| `[a:: x [b:: y]` | `b` = `y`; the first bracket never closes |
| `[ a:: b]`, `\[a:: b]`, `[a::]` | none |
| `- due:: 2026-01-01 [est:: 3]` | `due` = `2026-01-01`, `est` = `3` |
| `note:: see [due:: 2026-01-01] first` | `note` = `see`, `due` = `2026-01-01` |
| `note:: [due:: 2026-01-01]` | `due` only; `note` is empty |
| `owner:: [[Ann]], [[Bo]]` | `owner` = `[[Ann]], [[Bo]]`, text |
| `due:: "2026-01-09"` | `due` = `2026-01-09`, text until declared a date |
| `said:: "yes" and "no"` | `said` = `"yes" and "no"`, quotes kept |
| `see the due:: 2026-01-01 line` | none: bare, in mid-sentence |

Rule 3 differs from Dataview, which drops the line field when the line has a bracketed one. Serat then has one value more, cut at the bracket. conformance.md §5.2 lists it as `line-field-with-bracket`.

`tasks.text` removes the byte ranges this scan found. It does not search the text again with a second pattern, which could disagree.

### 3. One function decides a value's kind, declared or inferred

The shipped inference accepts any text that starts like a date (`2026-01-01 was busy`, `9999-99-99`) and stores it unchanged, while decision 4's coercion is strict and stores `T`. A note would then change value when its type was declared and removed again.

**Ruling: inference uses decision 4's coercion functions.** A literal is inferred as a boolean, a number or a date exactly when the function for that kind accepts it, tried in that order; otherwise it is text. So:

- **Yes, a space becomes `T` in `val_date`**, inferred or declared. `val_text` keeps the space.
- An impossible date, a date with trailing words and a date with an offset are inferred as text. So are `nan` and `inf`, which today are inferred as numbers.
- **Un-declaring a field runs the function named by `lit_kind` on `val_text`**, in Rust on the writer. Decision 4 first said this needed SQL alone, but SQL's number parsing is a second definition that could differ from Rust's. A quoted value has `lit_kind` `text` and stays text.

A rebuild and an un-declaration then agree because they run the same function on the same literal. #240 owes that as a property test over literals that include all of the above.

### 4. The stale mark that the short-transaction fallback needs

Option 3 of *How rows follow a changed declaration* needs a mark that readers can see and that survives a crash. A column on `types` cannot hold it: deleting a type note deletes its row, and the notes of that type still need their coercion undone. So it is a table keyed by type name.

```sql
CREATE TABLE types_stale (
    name       TEXT    PRIMARY KEY,         -- a type name, declared or no longer declared
    after_note INTEGER NOT NULL DEFAULT 0   -- notes of this type up to this id are done
) WITHOUT ROWID;
```

**The fallback is used** (§6 gives the measurement):

1. The commit that changes a declaration also inserts the name, or resets `after_note` to 0 if it is there. From that commit on, new writes coerce by the new declaration.
2. The writer re-coerces notes of that type in id order, in short transactions, and serves waiting saves between them. Each advances `after_note`. The last deletes the row in the same transaction.
3. After a crash, the writer resumes from the rows it finds at open. Re-coercing a note twice gives the same rows.
4. **The executor refuses a query that consulted a marked type**, in the same snapshot check as decision 5. A query with an untyped source consults every type, so any mark refuses it. Compiling again would not help, so this does not use decision 5's retry: the result is *retryable, types updating*, and the view keeps its rows until the next `index.changed`.
5. Violations of a marked type are not shown. FR-STR-02's second then ends at the commit that removes the mark.

The table was specified for version 14 whether or not option 1 passed its measurement, because adding it later would have cost a rebuild and a second look at every reader.

### 5. An inline field inside an HTML block is not indexed

The index gives an HTML block no `blocks` row today, so such a field has no `block_id`, and the CHECK on `fields` fails the whole batch. Of the two remedies, exclusion is chosen (rule 5 of §2). Wikilinks and tags in HTML are already skipped, and `a::b` in an attribute or a script is not the author's data. **In general, serat-parse emits a field only for a block that gets a row.** The writer must not rely on that alone: an inline field with no block id is skipped and logged, not allowed to fail a batch of up to 512 operations.

FR-STR-04 names code but not HTML among its exclusions. Product-analyst should add it.

### 6. Readings settled by the implementation (task #240)

The text above left these open. They are recorded as implemented, in `crates/serat-core` (`coerce.rs`, `schema.rs`) and `crates/serat-index` (`registry.rs`, `writer.rs`, `apply.rs`).

**Re-coercion runs in short transactions, always.** Done in one transaction, it made a save queued behind a change to every field of the benchmark vault's largest type (6,579 notes) wait 58 ms at the median, over NFR-PRF-03's 50 ms. That was on a shared 4-core container, not the reference machine. Every change to how a field is coerced is therefore marked in `types_stale` and worked off 512 notes at a time. There is no size below which it is done at once.

**A barrier waits for a settled index.** `flush` returns only when no type is marked, so a caller that waits on it never sees rows half re-coerced. `close_clean` and `resolve_links` do not wait: a mark left at close is on disk, and the next writer finishes it. A save does not wait on `flush` (design goal 2). A `flush` does hold the writer until the last step, so a save queued behind one is indexed after the whole re-coercion. During a rebuild's load, `flush` does not wait either: nothing is marked, and the coercion pass runs before the index is marked ready.

**The mark stays until a step succeeds.** A step that fails rolls back and leaves the mark and `after_note` as they were. A waiting `flush` returns the error, and the next one tries again at once. With no caller, the writer retries after one second. Until it succeeds, queries on that type stay refused as *types updating*, which is preferred to answering from rows of two declarations.

**The end is announced.** The transaction that removes the mark calls the commit observer again, also when no note declares the type any more, because a view refused in the meantime is waiting for it.

**`SchemaProvider` has no count of repeated keys.** How often a key occurs is a fact about one note's rows, not about the schema. A query reads it as `cN_n` (ADR-0022, `grammar/lowering.md`), and a write finds it in the bytes it has just read (ADR-0008).

**Renaming a type note is a change of declaration.** A rename carries no parse, so the index works from the stored row:

- With `name_src` `file`, the name is computed again from the new file stem, and `spec_json` and `spec_hash` are rewritten with it. Both the old and the new name then have their active declaration chosen again.
- With `name_src` `key`, the name stays. It is still chosen again, because the lowest path wins and the path has changed.

**A type named `type` is stored but never active.** `_types/type.md` without a `name` key keeps its `spec_json`, with `active = 0`, and is reported as reserved. Had the declaration been dropped, renaming the file to `project.md` would have left a note that declares nothing until it was next parsed, and the index would have differed from a rebuild (C-02). `any_history_of_type_edits_equals_a_rebuild` (`bench/budget/tests/type_registry.rs`) covers renames to and from `type.md`.

### What #240 owes because of this amendment

- `on_task` and `types_stale` added to `schema/001_init.sql` as architecture §4.6 gives them, in the commit that sets version 14. `on_task` has no default, so a writer that forgets it fails.
- A parser test for every row of the two tables above, and for a field in code and in HTML inside a list item.
- The property test of §3, and a test that deletes a type note.
- `the_task_rollup_takes_the_first_occurrence`: two `due` on one task line; `tasks.due` is the first.
- `a_required_field_only_on_a_task_line_is_reported_missing`.
- `an_inline_field_without_a_block_is_skipped_and_the_batch_commits`: the other operations of the batch are in the index.
- `a_query_on_a_stale_type_is_refused`: insert the mark by hand; a query on that type and one on an untyped source are refused as retryable, and one on another type runs.
- `recoercion_resumes_after_a_crash`: stop between two of its transactions and reopen; the rows equal a full rebuild and the mark is gone.
- **The frontmatter range fixes of ADR-0008 Amendment 1 §2 must cover `type`, `title` and flow lists**, not only ordinary scalars. `type: project # main` must bind to `project`. `title: Apollo # draft` must give `Apollo`. `lens: [pm, eng] # both` must be a list of two, where today the closing bracket is not last and the value is read as text.

### Consequences of the amendment

- A field on a task other than `due`, `owner` and `est` can be found by search but not by a query (the `task-fields` gap of conformance.md).
- Text such as `(std::vector)` reads as a field named `std`. That is the price of accepting `[due::2026-01-01]` without a space.

### Objections recorded for the amendment

- **rust-core-dev** raised the gaps ruled here in its implementability review, which reached the architect through the lead. It has not yet read these rulings.
- **vue-frontend-dev** and **test-engineer** were not consulted. The likeliest objection is to the child bullet in §1: a user may expect `- due::` under a task to be the task's.

### Amendment tested against

- **The DDL of architecture §4.6 for `on_task` and `types_stale`**, in a copy of `schema/001_init.sql` in SQLite 3.55.0: it loads, and refuses a frontmatter row marked as on a task.
- **The two new conformance cases for task fields**, by hand-written SQL in the shape of lowering.md §5 over rows typed in from the fixture, not through a parser or compiler.
- **The table in §2**, except its two quoted rows, by a throwaway Python scanner. Its link and code ranges were found by pattern, not by comrak, so the rows that depend on them need the parser tests above.
- **Not tested:** a real vault's inline fields. The corpus (#237) is the case that would test this.

## Amendment 2 (2026-12-25, task #273): `tasks.due` holds a date or nothing

**Serves:** FR-LNS-05, FR-STR-05, FR-STR-07. **Honours:** C-02, ADR-0002, ADR-0022.

**What was wrong.** Decision 4 fills `tasks.due` from the inferred value, whatever its kind. `task_rollup` therefore stores `soon`, `true` or `2026` there. SQ treats the column as a Date and compares by text, so in review `due > today()` returned the tasks with `due:: soon` and `due:: true`, and `due < today()` the one with `due:: 2026`. These are the plausible wrong rows that design goal 3 forbids.

**Ruling.**

- **`tasks.due` is set only when the inferred value is a date** (`FieldValue::Date`), with or without a time. Otherwise it is NULL. `est` already works this way for numbers. `owner` is unchanged, because any scalar is readable as a name.
- **A quoted date does not count.** `due:: "2026-01-09"` is inferred as text (Amendment 1 §2), and only a declaration can make a date of it. The roll-up follows no declaration, so the task has no `due`. This agrees with `date(mood)` in the conformance case `inline-quoted`, which is missing for the same reason.
- **The first occurrence still decides**, even when it is not a date. A later date does not replace it (Amendment 1 §1).
- **The text is not lost.** The row in `fields` keeps the literal in `val_text`, with `on_task = 1`, and search finds it.
- **It is not reported as a violation today.** Violations leave out task-line fields (Amendment 1 §1, FR-STR-01), and the roll-up has no declaration to violate. Telling the user that a task's `due` was not understood needs a requirement first; that is a question for product-analyst.

**Alternatives.** Filtering in the compiler was rejected: every reader of the column would have to repeat it, and `ix_tasks_open` would still hold the text. Accepting quoted dates here alone was rejected, because one literal would then have two kinds.

**What #277 owes** (rust-core-dev):

- The change in `task_rollup`, and `INDEX_VERSION` 17. No column changes, but the stored values do, so an index built before it must be rebuilt (ADR-0002).
- The comment on `tasks.due` in `schema/001_init.sql`: a date, or NULL.
- `a_task_due_that_is_not_a_date_is_null`, for a word, a boolean, a number, a list and a quoted date, and for a non-date followed by a date.
- Removing the *Owed* mark from the conformance case `task-due-only-dates`, and the interim sentence from `grammar/lowering.md` §4.

**Objections recorded.** None from a consulted teammate. code-reviewer reproduced the wrong rows. The likeliest objection is that a user who quotes every date loses `due` on tasks without being told; it is the reason for the product question above.
