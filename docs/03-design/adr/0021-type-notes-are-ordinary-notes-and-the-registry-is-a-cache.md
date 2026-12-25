# ADR-0021: Type notes are ordinary notes; the registry is a cache

**Status:** proposed (task #232; to be reviewed by rust-core-dev and test-engineer before #240 starts) · **Date:** 2026-12-25 · **Serves:** FR-STR-01, FR-STR-02, FR-STR-04, FR-STR-05, FR-STR-07, US-09, US-10
**Honours:** C-01 (plain Markdown), C-02 (the index is disposable), C-03 and ADR-0010 (one statement per query), ADR-0001 (one writer, never a parser), ADR-0002 (rebuild, no migration), ADR-0003 (field pivot), ADR-0020 (the commit observer announces)
**Source:** P2 plan workstream A.1 (`docs/01-planning/plan-p2-structure.md` §4, §7). The DDL is in architecture.md §4.6; `schema/001_init.sql` receives it in task #240.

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
| `name` (note level) | The type name, taken verbatim. If absent, the name is `serat_core::fold_case` of the file stem, so `Project.md` declares `project`. `type` is reserved. |
| `fields` | Required, may be `[]`. **List order is the field order** used by FR-VIW-08 and by completion; there is no `order` key. |
| `name` (entry) | Required. Same character set as a frontmatter key. Compared exactly. `type` cannot be declared. A name that is not also an inline key (ASCII letters, digits, `_`, `-`, starting with a letter or `_`) is valid but **frontmatter only**; see below. |
| `type` (entry) | `text`, `number`, `date`, `boolean` or `list`. Default `text`. |
| `items` | For `list` only: the scalar kind of each item. Default `text`. |
| `required` | `true` or `false`. Default `false`. |
| `values` | The enumeration. Each value must coerce to the field's kind (to `items` for a list). Compared exactly. |
| `default` | Must coerce, and must be in `values` if that is given. **Used only when Serat creates the field** (FR-VIW-08, FR-LNS-08). It is never written to the index: a note without the field has no value. |

- Entries are flat maps in a block list. `values` and a list's `default` may be a flow or a block list, because Obsidian's property editor rewrites one as the other. serat-parse gets a scanner for this shape alone, used only on notes with `type: type`; no YAML dependency is added.
- **An entry with anything invalid in it is refused whole and reported; the other entries stand.** An unknown entry key is reported and ignored. A duplicate field name keeps the first entry. If `fields` is missing or is not a list of maps, or the name is reserved, the note declares nothing.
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

Coercion reads the **literal as written**, with quotes removed, never the inferred value. Two changes make that possible: `val_text` always holds the literal, and a new column `fields.lit_kind` holds the kind the parser inferred. A removed declaration can then be undone in SQL alone, including for a quoted `"2026"`, which a list item reads as text.

| Declared | Accepted | Column set besides `val_text` |
|---|---|---|
| `text` | Everything | none |
| `number` | A finite decimal; `nan` and `inf` are refused | `val_num` |
| `date` | A real calendar date `YYYY-MM-DD`, optionally with `T` or a space and `HH:MM[:SS[.fff]]`; stored with `T` | `val_date` |
| `boolean` | `true` or `false`, any case | `val_bool` |
| `list` | Each item by `items`; a scalar is a list of one | per item |

A UTC offset or `Z` on a date is refused, because `val_date` relies on lexical order and mixed offsets would sort wrongly. Accepting them later is additive.

**A value that does not coerce is indexed as text and reported, never dropped.** Its row keeps the literal in `val_text` and leaves every typed column NULL. It stays searchable, and a range predicate cannot match it.

Violations are derived at read time from `types` and `fields`; there is no violations table. Each names the note and the field (FR-STR-01):

- **not coercible**: the declared kind's column is NULL on a row that exists;
- **missing**: a required field has no row;
- **not in `values`**: the literal is outside the enumeration;
- **several values**: a scalar field has more than one row, from a list or from repeated keys.

For *several values* the governing row is the one with the lowest `fields.id`. Rows are inserted frontmatter first, then in body order. The SQ lowering must join that row only, or the pivot of ADR-0003 multiplies the note (obligation on #233). Fields a type does not declare are inferred and are not violations.

**`tasks.due`, `tasks.owner` and `tasks.est` do not follow declarations.** They stay a fixed roll-up of the task block's inline fields, computed from the inferred value as `task_rollup` (`crates/serat-index/src/apply.rs`) does today, and re-coercion never updates them. A task query spans notes of every type, and `ix_tasks_open` needs `due` to mean one thing across the vault. A type that declares `due` as `text` therefore changes that note's `fields` rows and not its tasks. Because the roll-up does not depend on the registry, a type edit cannot leave it stale. This answers the question the `tasks` comment in `schema/001_init.sql` left to P2; #240 updates that comment.

**Open, for #236: which body positions count as an inline field.** FR-STR-04 says "anywhere in a note body" and US-10 says "mid-paragraph". The parser accepts a field only at the start of a line or after a list marker, and not the bracketed `[due:: 2026-01-01]`. The question is recorded in architecture.md §Open design questions and must be ruled before #240 indexes inline fields. Whatever is ruled, the coercion rules above apply unchanged to the fields found.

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
