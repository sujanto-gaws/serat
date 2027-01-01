-- Serat index schema — 001_init.sql
--
-- Serves:  FR-VLT-02, FR-STR-03, FR-NAV-02, FR-NAV-04, FR-BIN-02, NFR-CMP-01,
--          NFR-PRF-03, NFR-PRF-04, NFR-PRF-05, NFR-REL-02
-- Honours: ADR-0001 (single-writer actor), ADR-0002 (rebuild instead of migrate),
--          ADR-0003 (field pivot by LEFT JOIN, typed value columns)
-- Design:  docs/03-design/architecture.md §3.4, §4; PRD appendix "Data dictionary"
--
-- This file is the definition of the index. Where docs/03-design/architecture.md
-- and this file disagree, this file is correct (architecture.md, §Context diagram).
--
-- It runs as delivered:
--     sqlite3 <vault>/.serat/index.db < schema/001_init.sql
--
-- SCOPE. This is the P0 subset: notes, blocks, fields, links, tasks, the
-- full-text index, and the index's own stamp. Deliberately absent, with the
-- phase that adds them:
--   (assets(note_id, mime, bytes) is the P1 slice and exists since user_version 8,
--   task #17; sidecar_path has been written since the same version. The extraction
--   columns exist since user_version 14; nothing writes them until FR-BIN-04.)
--   Withdrawn from this list by architecture §4.5 (task #4), reasons kept
--   because a reason for an absence is the one a remover reads:
--       ix_links_dst_path — shipped as the partial ix_links_unresolved; a full
--         index on links(dst_path) would cost the rebuild once per link (F-373)
--       ix_blocks_ref — UNIQUE(note_id, ord) already indexes note_id, so a
--         block reference scans one note's dozen blocks
--   P4  chunks(id, note_id, block_lo, block_hi, text) and the sqlite-vec
--       virtual table chunk_vec(chunk_id, embedding FLOAT[384])
--                                                   — FR-AIX-01, ADR-0009
-- Adding any of them is a schema change, and a schema change means "drop the
-- file and rebuild" (ADR-0002). That is why they are not stubbed here: an empty
-- table that P2 will redefine buys nothing when the upgrade path is rm.
--
-- The extraction cache is NOT in this file and never will be. It is expensive to
-- recompute, so it lives outside the index, keyed by content hash and extractor
-- version, and survives an index wipe (architecture.md §7.2, §4.3).
--
-- ============================================================================
-- Connection settings
-- ============================================================================
--
-- journal_mode is persistent (it lives in the file header); the rest are
-- per-connection and MUST be set by serat-index on every connection it opens,
-- writer and readers alike. They are repeated here so that the connection that
-- loads this file behaves like the ones that follow it.
--
--   foreign_keys = ON     -- Set it explicitly on every connection, and know
--                            why: finding F-08 established that our vendored
--                            SQLite is compiled with DEFAULT_FOREIGN_KEYS, so
--                            cascade already fires without it. It is set anyway
--                            because the stock default is OFF and depending on a
--                            vendored build flag is precisely what changes
--                            silently at a version bump. Without it every ON
--                            DELETE CASCADE below is decoration, and blocks_fts
--                            keeps hits for text that no longer exists.
--   busy_timeout = 5000   -- readers never block the single writer under WAL
--                            (ADR-0001), but the checkpointer can.

PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;
PRAGMA synchronous = NORMAL;

-- ----------------------------------------------------------------------------
-- Index version stamp (ADR-0002, NFR-REL-02)
-- ----------------------------------------------------------------------------
-- user_version is NOT a migration marker and there is no upgrade path to a
-- higher one. It exists so that opening the index is a two-way decision and
-- never a three-way one:
--
--     user_version == INDEX_VERSION  ->  open it
--     anything else                  ->  delete the file and rebuild
--
-- There is deliberately no migration machinery to read this value with.
--
-- IT IS NOT A SCHEMA VERSION, and the constant is deliberately not named for
-- one. Bump it in the same commit as EITHER of:
--
--   * a change to any statement in this file; or
--   * a change to what the indexer extracts from input that has not changed --
--     a parser that starts recognising an inline field it used to ignore, a
--     block-kind mapping that stops dropping HTML, a different FTS tokenizer.
--
-- The second case is the one that gets missed, and it was missed here: this
-- comment used to say "any statement in this file", which is a rule no author
-- of a parse change would think applied to them. The failure is silent -- the
-- schema matches, the vault matches, every open check passes, and the rows are
-- quietly derived by a version of the code that no longer exists (F-134).
--
-- One number rather than two. A second constant for the derivation layer would
-- carry the same discipline, the same absence of any test that can enforce it,
-- and one more thing to forget; and both cases have the identical remedy and
-- the identical cost to the user, which is one rebuild. What made a single
-- number look insufficient was its name, and a name is cheaper to fix than a
-- mechanism is to add.

-- user_version 9 (task #57): no DDL change; serat-parse now reads block-style frontmatter
-- lists, so every `aliases:`/`tags:` item the old derivation skipped is a fields row.
-- user_version 10 (task #14): index_meta.clean_close, the unclean-shutdown marker; and a note
-- the parser refuses is indexed as a bare row (task #58) rather than skipped.
-- user_version 11 (task #66, ADR-0015 section 2 as amended): notes.size, and
-- index_meta.caught_up_from_ms. A coarse-mtime filesystem (FAT/exFAT 2 s, some network and
-- sync mounts) can leave a rewrite's mtime equal to the one recorded; the catch-up now also
-- compares size, and re-hashes any file whose disk mtime is within 2 s of the start of the
-- last completed catch-up. Residual: a same-size rewrite outside that window that keeps its
-- mtime is not seen (A-03).
-- user_version 12 (task #86, FR-NAV-04, US-03): links.field_key, the frontmatter key whose
-- byte range contains the link (NULL for a body link). Derived from file bytes only (C-02).
-- user_version 13 (task #184, FR-EDT-03, NFR-CMP-01, US-03): blocks.heading_level, the ATX/setext
-- level (1..6) of a heading block, NULL for every other kind. R7 returns it so a `[[Note#A#B]]`
-- subpath can require B to sit under A. Derived from file bytes only (C-02).
-- user_version 14 (task #240; FR-STR-03, FR-STR-04, FR-STR-05; ADR-0021 and Amendment 1,
-- ADR-0008 Amendment 1): fields.lit_kind and fields.on_task, val_text is the literal as
-- written, the types and types_stale tables. The derivation changes too: bracketed and
-- indented inline fields, none in code or raw HTML, quoted values are text, dates are real
-- ones and stored with T, and a frontmatter value ends before its comment.
-- user_version 15 (task #251; FR-NAV-01, FR-NAV-02, ADR-0003): derivation only. A Markdown
-- link inside a nested list item is one links row, not one per level of nesting.
-- user_version 16 (task #270; FR-VLT-12, US-43; ADR-0018 item 6 and C10): notes.local, and a
-- row has an empty hash exactly when its file is not stored locally. Derived from the file's
-- attributes on disk, never from .serat/ (C-02).
-- user_version 17 (task #277; FR-STR-05, FR-LNS-05; ADR-0021 Amendment 2): derivation only.
-- tasks.due holds a date or NULL.
-- user_version 18 (task #297; NFR-PRF-05, FR-STR-06, FR-VLT-12; ADR-0022 Amendment 2):
-- ix_links_dst is (dst_note, src_note), and the partial ix_notes_not_local. No derivation
-- change.
-- user_version 19 (task #343; NFR-PRF-05, NFR-PRF-03, NFR-PRF-04, FR-STR-06; ADR-0022
-- Amendment 4): ix_fields_note_key is (note_id, key, on_task, val_text). Amendment 5
-- (task #346): the partial ix_links_tag, under the same version. No derivation change.
-- user_version 20, merged to main as one so that every vault is re-indexed once:
-- * notes.unread_reason and the partial ix_notes_unread (#402; US-05, FR-NAV-01,
--   FR-VLT-01; architecture.md 3.1.2, *Ruling (task #402)*). A note that cannot be read from
--   disk gets a row by name only (#404), so an empty hash means "never read", not only
--   "online only".
-- * The words of frontmatter values in full-text search, one `frontmatter` block a note
--   (#380; FR-STR-01, US-09).
-- * fields_refused, the key that ends at a colon followed by a space, and typed
--   problems_json (#379; FR-STR-01, FR-STR-05, US-09).
-- * Derivation only, from parser fixes: #400, #408, #409 and #413; #397, with CRLF line
--   endings a wikilink no longer runs across a blank line (FR-NAV-01, FR-STR-04); #401, a
--   task's box is stored where it is or not at all (ADR-0008); #426, the first line that is
--   exactly `---` closes the frontmatter, whatever its line ending (FR-NAV-01).
-- * Derivation only, #415 (FR-NAV-01, FR-EDT-04; architecture.md 9.3): \[[a]] and \#t are
--   text, [[a^x]] is block x of note a, and a link or tag inside an inline HTML tag or
--   comment is none, which no longer hides a field behind it.
-- * Derivation only, #402 (FR-STR-06, FR-NAV-04; architecture.md 9.3): a # after an ASCII
--   letter or digit, / & or ]( opens no tag, and [[a #H]] is a link to a.
-- Beside INDEX_VERSION stands a list of version and hash of what a fixed set of notes
-- derives; a test compares it.
PRAGMA user_version = 20;

-- ============================================================================
-- Tables
-- ============================================================================

-- ----------------------------------------------------------------------------
-- index_meta — what this index is, so that opening it is cheap (§3.4)
-- ----------------------------------------------------------------------------
-- Exactly one row. Every column here describes the INDEX, not the vault: it is
-- derived, disposable and re-derivable by a rebuild, so it does not breach C-02.
-- Nothing about the user's notes may ever be added to it.
--
-- Read on the cold-start path (NFR-PRF-01) to answer "may I use this file?"
-- without paying for PRAGMA quick_check. See architecture.md §3.4.
--
-- INVARIANT for serat-index: any transaction that changes the number of rows in
-- notes updates note_count in the SAME transaction. The cold-start check
-- compares them, so a lag between them is indistinguishable from corruption.
CREATE TABLE index_meta (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    schema_version  INTEGER NOT NULL,      -- must equal PRAGMA user_version
    indexer_version TEXT,                  -- crate version that built it. DIAGNOSTIC ONLY:
                                           -- nothing reads it and nothing should. What
                                           -- invalidates an index is user_version above;
                                           -- wiring a check to a crate version would
                                           -- rebuild 20,000 notes for a patch release that
                                           -- changed a log message (F-134).
    vault_root      TEXT,                  -- canonical vault path this index was built from
    built_at        INTEGER,               -- unix seconds, last completed full rebuild
    note_count      INTEGER NOT NULL DEFAULT 0,  -- must equal (SELECT count(*) FROM notes)
    state           TEXT NOT NULL DEFAULT 'building'
                    CHECK (state IN ('building', 'ready')),
    -- 1 only while no session holds the index open, and only once everything the
    -- session committed has reached the database file. It is cleared, durably
    -- (synchronous = FULL for that one commit), when a session opens the index, and
    -- set again when the session closes after a TRUNCATE checkpoint; a full rebuild
    -- leaves it 1. A 0 found at open therefore means the last session did not close
    -- cleanly, and since the index side of a save does no fsync (architecture
    -- 3.1.1 item 6) a commit may have been lost. It schedules the background
    -- quick_check and is reported in telemetry. It does not select the catch-up
    -- mode: since task #64 every open compares each file's mtime with notes.mtime
    -- as well as the paths (ADR-0015 section 2, FR-VLT-04, A-03). It is the
    -- index's own state, re-derived by a rebuild (C-02).
    clean_close     INTEGER NOT NULL DEFAULT 0 CHECK (clean_close IN (0, 1)),
    -- Unix ms, wall clock, taken before the walk of the last catch-up that COMPLETED (or of
    -- the rebuild that built this index). The next catch-up re-hashes every file whose disk
    -- mtime is >= this minus 2000 ms, whatever notes.mtime says: a rewrite landing in the
    -- same coarse-mtime tick as the last indexing is otherwise invisible. Written only on
    -- completion, so a crash mid catch-up does not advance it. 0 (a fresh index) makes
    -- every file a candidate. The index's own state, re-derived by a rebuild (C-02).
    caught_up_from_ms INTEGER NOT NULL DEFAULT 0 CHECK (caught_up_from_ms >= 0)
);

-- ----------------------------------------------------------------------------
-- notes — one row per Markdown file, and one per asset (kind='asset')
-- ----------------------------------------------------------------------------
-- FR-VLT-02: every column is derived from the file. Nothing here is a place to
-- put state the Markdown does not encode.
CREATE TABLE notes (
    id           INTEGER PRIMARY KEY,
    path         TEXT    NOT NULL UNIQUE,  -- vault-relative, canonical, / separated
    -- The file name WITH its extension. This is what a bare `[[wikilink]]` or
    -- `![[embed]]` names: Obsidian resolves a target with no `/` in it by file
    -- name anywhere in the vault, not by path and not by frontmatter title
    -- (NFR-CMP-01). Stored rather than computed because resolution joins on it
    -- once per link -- 212,378 of them on the 20k vault -- and a derived
    -- basename cannot use an index (F-312).
    --
    -- With the extension rather than without, because one column then serves
    -- both halves: a note link omits `.md` and matches `file_name = target ||
    -- '.md'`, while an asset embed carries its own extension (`![[report.pdf]]`)
    -- and matches `file_name = target` directly. Assets are linkable by §7.3,
    -- so excluding them here silently drops every embed (F-313).
    file_name    TEXT,
    -- Case-insensitive link resolution (user_version 6, task #15; architecture §4.5,
    -- §9.3; NFR-CMP-01). fold_case() of file_name and of path, computed in RUST
    -- (serat_core::fold_case: per-character Unicode lowercasing, final sigma to
    -- sigma) and stored, so the resolver is a binary `=` against an ordinary index
    -- and no SQL function is registered (C-03). NOT COLLATE NOCASE, which folds ASCII
    -- only. The columns, ix_notes_file_name, ix_notes_path_fold, links.dst_fold,
    -- ix_links_unresolved and EVERY comparison in crates/serat-index/src/resolve.rs
    -- change together: any one left on the raw column turns the per-link join into a
    -- scan (F-371). Changing fold_case is a schema change: drop and rebuild (ADR-0002).
    file_name_fold TEXT,
    path_fold    TEXT,
    title        TEXT,                     -- frontmatter title, else H1, else filename
    type         TEXT,                     -- declared type name; NULL = untyped (P2)
    lens         TEXT,                     -- role lens (P3)
    folder_tier  TEXT CHECK (folder_tier IS NULL OR
                             folder_tier IN ('inbox','project','system','note','ref')),
    kind         TEXT    NOT NULL CHECK (kind IN ('note','asset')),
    -- Both are vault-relative, canonical and / separated, exactly as `path` above.
    -- Stated rather than left to inference (task #120): `asset_path` is bound to the same
    -- parameter as `path` by `upsert_asset` and is byte-identical to it on every row that
    -- has one, while `sidecar_path` is written (since user_version 8, task #17) as the path of the
    -- sibling `<asset path>.md` note, by name alone and byte for byte (ADR-0005,
    -- ADR-0017), so its premise is now exercised rather than vacuous. An
    -- absolute path in either column would silently break the open check's identity probe,
    -- which joins these names onto the vault root.
    asset_path   TEXT,                     -- kind='asset': the binary this row stands for
    sidecar_path TEXT,                     -- kind='asset': the .md carrying its frontmatter
    mtime        INTEGER NOT NULL,         -- filesystem mtime at last index
    size         INTEGER NOT NULL,         -- file size in bytes at last index; the catch-up
                                           -- compares it with mtime (user_version 11)
    hash         TEXT    NOT NULL,         -- blake3 of file bytes; the hash gate (§3.1)
                                           -- and the stale guard (§6.1) read this;
                                           -- '' when the file was never read: local
                                           -- = 0, or unread_reason = 'not_readable';
                                           -- 64 zeros when the writer could store only
                                           -- the name (#423 rule 2): tried again by
                                           -- every comparison
    -- 0: an online-only file (cloud placeholder), listed by path, size and mtime and never
    -- read (FR-VLT-12, ADR-0018 item 6). It has no blocks, fields or links. 1 everywhere the
    -- platform gives no signal, Linux included (A-09).
    local        INTEGER NOT NULL DEFAULT 1 CHECK (local IN (0,1)),
    word_count   INTEGER,
    -- Why Serat could not read this note (tasks #402 and #404, user_version 20).
    unread_reason TEXT CHECK (unread_reason IS NULL OR
                              unread_reason IN ('parser_failed','not_utf8','not_readable')),
    -- NULL: it was read, or it is an asset, or it is online only and was not tried. Set from
    -- this build's attempt to read the file, in the same upsert, and never carried over from
    -- an earlier row (C-02). 'not_readable' (task #404): the disk refused, so there are no
    -- bytes and hash = ''.
    CHECK (unread_reason IS NULL OR (kind = 'note' AND local = 1)),
    -- kind='note' rows describe a Markdown file directly; only assets carry the
    -- two indirection paths. Enforced rather than assumed (design goal 3).
    CHECK (kind = 'asset' OR (asset_path IS NULL AND sidecar_path IS NULL)),
    -- Both directions, so a path-only writer that forgets `local` fails on the DEFAULT.
    CHECK ((hash = '') = (local = 0 OR unread_reason IS 'not_readable'))
);

-- ----------------------------------------------------------------------------
-- assets — the P1 slice of the binary table (user_version 8, task #17)
-- ----------------------------------------------------------------------------
-- One row per notes row with kind = 'asset' (FR-BIN-01; architecture §7.4), written
-- by the same upsert_asset call on the rebuild and the incremental path. MIME comes
-- from the extension through serat_core::mime_for_path (never from content), size
-- from the walk's stat. The extraction columns arrive with P2's schema change, which
-- under ADR-0002 costs a rebuild and nothing else. note_id is the rowid, so no
-- further index is needed, and the cascade is a rowid lookup.
CREATE TABLE assets (
    note_id       INTEGER PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
    mime          TEXT    NOT NULL,
    bytes         INTEGER NOT NULL,
    extract_state TEXT    NOT NULL DEFAULT 'pending'
                  CHECK (extract_state IN ('pending','extracted','failed','unavailable')),
    content_hash  TEXT,                    -- blake3 of the bytes the outcome describes; half of the cache key
    extractor     TEXT,
    extractor_ver INTEGER,                 -- the other half of the cache key
    extracted_at  INTEGER,                 -- unix seconds, copied from the cache entry
    extract_error TEXT,
    page_count    INTEGER,                 -- pages, slides or sheets
    needs_ocr     INTEGER CHECK (needs_ocr IS NULL OR needs_ocr IN (0,1)),
    truncated     INTEGER CHECK (truncated IS NULL OR truncated IN (0,1)),
                                           -- a limit was reached; the text is incomplete (ADR-0024)
    CHECK (extract_state NOT IN ('extracted','failed')
           OR (content_hash IS NOT NULL AND extractor IS NOT NULL AND extractor_ver IS NOT NULL)),
    CHECK ((extract_state = 'failed') = (extract_error IS NOT NULL))
);

-- ----------------------------------------------------------------------------
-- blocks — the granularity Serat indexes at (§4.1)
-- ----------------------------------------------------------------------------
-- Block references, AI citations, writable views and binary extraction all fall
-- out of this one table. A block is anchored EITHER by a byte range in a
-- Markdown file OR by a locator inside a binary, never by both.
CREATE TABLE blocks (
    id           INTEGER PRIMARY KEY,
    note_id      INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    ord          INTEGER NOT NULL,         -- position within the note, 0-based
    kind         TEXT    NOT NULL CHECK (kind IN
                     ('para','heading','task','code','list','quote','table','html',
                      'frontmatter')),
                 -- 'html' is here and 'rule' is not, deliberately. A raw HTML
                 -- block holds text people search for — a pasted table, an
                 -- embedded callout — and dropping it silently costs full-text
                 -- hits, which design goal 5 forbids. A thematic break holds
                 -- nothing, so a row per '---' across 20,000 notes is pure cost
                 -- and serat-parse emits none. 'frontmatter' (#380) is one row
                 -- a note, after its body blocks: the words of its property
                 -- values, for full-text search only. No field, link or task
                 -- names it: fields carry their own byte ranges, and the CHECK
                 -- on fields says a frontmatter field has no block.
                 -- Finding F-20, raised by rust-core-dev before I3 emitted a
                 -- single row.
    block_ref    TEXT,                     -- author-supplied ^id
    heading_path TEXT,                     -- breadcrumb of enclosing headings (§8.1)
    heading_level INTEGER CHECK (heading_level IS NULL OR heading_level BETWEEN 1 AND 6),
                                           -- 1..6 for kind='heading', NULL otherwise (user_version 13)
    text         TEXT,                     -- plain text; the FTS content column
    byte_start   INTEGER,                  -- NULL for extracted blocks
    byte_end     INTEGER,                  -- the write-back handle (§6.1, ADR-0008)
    locator      TEXT,                     -- inside a binary: p:12, s:7, Sales!A1:D20
    UNIQUE (note_id, ord),
    CHECK ((byte_start IS NULL) = (byte_end IS NULL)),
    CHECK (byte_start IS NULL OR byte_end >= byte_start),
    -- A block is anchored in bytes or by locator. Both would mean two truths
    -- about where it came from, and the patcher would have to choose.
    CHECK (byte_start IS NULL OR locator IS NULL)
);

-- ----------------------------------------------------------------------------
-- fields — the EAV table the query compiler pivots (ADR-0003, §4.2)
-- ----------------------------------------------------------------------------
-- The value goes in at most ONE typed column of val_num / val_date / val_bool,
-- chosen at index time, with val_text always carrying the literal as written (quotes
-- removed) for display, untyped fields and re-coercion (ADR-0021 decision 4). That is what lets the compiler
-- know at plan time which column a comparison touches, so a date range is an
-- indexed scan and not a per-row string parse (FR-STR-05, NFR-PRF-05).
--
-- id is load-bearing: it is the __fid every editable view cell carries back to
-- the write-back patcher (§5.2, §6.1). Do not make this table WITHOUT ROWID.
CREATE TABLE fields (
    id         INTEGER PRIMARY KEY,
    note_id    INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    block_id   INTEGER REFERENCES blocks(id) ON DELETE CASCADE,
    key        TEXT    NOT NULL,
    val_text   TEXT,
    lit_kind   TEXT    NOT NULL CHECK (lit_kind IN ('text','num','date','bool')),
                                           -- the kind serat-parse inferred, before any declaration
    val_num    REAL,
    val_date   TEXT,                       -- ISO-8601, so lexical order is chronological
    val_bool   INTEGER CHECK (val_bool IS NULL OR val_bool IN (0,1)),
    source     TEXT    NOT NULL CHECK (source IN ('frontmatter','inline')),
    -- 1: written on a checkbox item, so the task's and not the note's (ADR-0021
    -- Amendment 1 §1). Every read of a note's own value has on_task = 0. No DEFAULT,
    -- so a writer that forgets it fails.
    on_task    INTEGER NOT NULL CHECK (on_task IN (0,1)),
    byte_start INTEGER,                    -- start of the VALUE's bytes: the patch target
    byte_end   INTEGER,
    -- Frontmatter fields belong to the note, inline fields to the block they were
    -- written in. FR-STR-03 indexes both identically; their provenance differs.
    CHECK ((source = 'frontmatter') = (block_id IS NULL)),
    CHECK (on_task = 0 OR source = 'inline'),
    CHECK ((byte_start IS NULL) = (byte_end IS NULL)),
    CHECK (byte_start IS NULL OR byte_end >= byte_start)
);

-- ----------------------------------------------------------------------------
-- fields_refused — a key whose frontmatter value was not read, or only in part
-- (#379; FR-STR-01, US-09). Such a key has no frontmatter row in `fields`. Only keys a
-- type can declare, and `type`, are kept: nothing can ask for another. It is not a row
-- in `fields`, which every pivot and filter would have to exclude.
-- ----------------------------------------------------------------------------
CREATE TABLE fields_refused (
    note_id INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    key     TEXT    NOT NULL,
    reason  TEXT    NOT NULL CHECK (reason IN
                ('nested','unquoted_link','block_text','continued','quote','syntax')),
    PRIMARY KEY (note_id, key)
) WITHOUT ROWID;

-- ----------------------------------------------------------------------------
-- types — one row per type note (FR-STR-01, FR-STR-02; ADR-0021, architecture §4.6)
-- ----------------------------------------------------------------------------
-- A cache of declarations whose source is the notes (C-02). The key is note_id, not
-- the name: two notes may declare one name, and both must be visible to report it.
CREATE TABLE types (
    note_id       INTEGER PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
    name          TEXT    NOT NULL,        -- compared exactly with notes.type
    name_src      TEXT    NOT NULL CHECK (name_src IN ('key','file')),
                                           -- 'file': recompute name when the note is renamed
    spec_json     TEXT,                    -- canonical declaration; NULL if the note declares nothing valid
    spec_hash     TEXT,                    -- blake3 of spec_json; a compiled query carries it
    problems_json TEXT    NOT NULL DEFAULT '[]',  -- refused entries, for display
    active        INTEGER NOT NULL DEFAULT 0 CHECK (active IN (0,1)),
    CHECK ((spec_json IS NULL) = (spec_hash IS NULL)),
    CHECK (active = 0 OR spec_json IS NOT NULL)
);
-- At most one declaration in force per name: the lowest path among the valid ones.
CREATE UNIQUE INDEX ux_types_active ON types(name) WHERE active = 1;

-- Which types are still being re-coerced (ADR-0021 Amendment 1 §4). Written by the
-- commit that changes a declaration, removed by the last of the writer's short
-- re-coercion transactions; the executor refuses a query that consulted a type listed
-- here.
CREATE TABLE types_stale (
    name       TEXT    PRIMARY KEY,         -- a type name, declared or no longer declared
    after_note INTEGER NOT NULL DEFAULT 0   -- notes of this type up to this id are done
) WITHOUT ROWID;

-- ----------------------------------------------------------------------------
-- links — the graph. Backlinks read dst, rollups read src (§4.4)
-- ----------------------------------------------------------------------------
CREATE TABLE links (
    id            INTEGER PRIMARY KEY,
    src_note      INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    src_block     INTEGER REFERENCES blocks(id) ON DELETE CASCADE,
    dst_path      TEXT,                    -- raw target as written, before resolution
    dst_fold      TEXT,                    -- fold_case(dst_path), computed in Rust: what resolution compares
    dst_note      INTEGER REFERENCES notes(id) ON DELETE SET NULL,
    dst_block_ref TEXT,                    -- targeted ^id
    kind          TEXT NOT NULL CHECK (kind IN ('wiki','embed','md','tag','unresolved')),
    alias         TEXT,
    field_key     TEXT,                    -- frontmatter key containing the link; NULL in the body,
                                           -- and in a value with no row in fields (refused, #379)
    -- A tag names no note and never will, so it can never carry a dst_note.
    -- Structural rather than remembered: see the note below.
    CHECK (kind <> 'tag' OR dst_note IS NULL)
);
-- Resolution. kind records how the link was written; dst_note records whether it
-- found a target. The test for "unresolved, and worth retrying when a new note
-- appears" is therefore NOT dst_note IS NULL on its own:
--
--     dst_note IS NULL AND kind <> 'tag'
--
-- because a tag has no target by construction, and a re-resolution pass that
-- trusts the shorter predicate would try to resolve every tag in the vault on
-- every pass, forever. Tags live in this table on purpose — tag search and the
-- link graph are then one mechanism rather than two, which is the same reasoning
-- that makes a task a block — and the CHECK above is what keeps the longer
-- predicate honest instead of merely documented. Finding F-22, caught by
-- rust-core-dev reading the DDL against its own comment before any code
-- depended on it.
--
-- P1 (task #13, FR-NAV-04) adds the re-resolution pass this predicate was written
-- for, and with it ix_links_unresolved (below, with the other links indexes) so the
-- predicate is cheap where it now runs on every incremental save, not only during a
-- rebuild's one full pass.
--
-- ON DELETE SET NULL on dst_note is what makes deleting a note mark every
-- inbound link unresolved in the same statement, so the index can never hold a
-- dangling note id — and the re-resolution pass has dst_path to work from.

-- ----------------------------------------------------------------------------
-- tasks — a task is a block, not a new mechanism (§10.4)
-- ----------------------------------------------------------------------------
CREATE TABLE tasks (
    id         INTEGER PRIMARY KEY,
    note_id    INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    block_id   INTEGER NOT NULL REFERENCES blocks(id) ON DELETE CASCADE,
    status     TEXT    NOT NULL,           -- the raw marker: space, x, /, -, > ...
    done       INTEGER NOT NULL CHECK (done IN (0,1)),
    text       TEXT,                       -- task text with inline fields stripped
    due        TEXT,                       -- from due::   (ISO-8601 date, or NULL)
    owner      TEXT,                       -- from owner::
    est        REAL,                       -- from est::   (the usual rollup target)
    byte_start INTEGER,                    -- just the marker byte: the patch target; NULL if
                                           -- the parser could not tell where it is (#401)
    byte_end   INTEGER,
    CHECK ((byte_start IS NULL) = (byte_end IS NULL)),
    CHECK (byte_start IS NULL OR byte_end >= byte_start)
);
-- due, owner and est are denormalised from inline fields, and serat-index fills
-- them from the field rows it is already writing — not serat-parse. They do NOT
-- follow declarations (ADR-0021 decision 4): a task query spans notes of every
-- type, so ix_tasks_open needs due to mean one thing across the vault. They are a
-- fixed roll-up of the fields on the task's own item, from the inferred value, the
-- first occurrence of each key in the file (Amendment 1 §1). serat-index needs no
-- Markdown knowledge for this: it reads field keys off rows, never off a document.
--
-- byte_start/byte_end are Task::marker_range — just the character between the
-- brackets, the smallest possible instance of ADR-0008 (F-237). Mirrors fields'
-- pair rather than inventing a second shape for the same idea: a recorded range
-- lets §6.1 step 3 verify the byte it is about to patch still holds what it
-- claims (Task::is_box), the same way it does for a field, instead of the P2 patcher re-locating
-- a task marker by rescanning the block — a second definition of where it is.
--
-- Why both status and done: status keeps the author's marker, because a vault
-- that uses / for in-progress must survive a round trip (C-01). done is the
-- binary projection ix_tasks_open is partial on. The marker-to-done mapping is
-- computed by serat-parse and written here — it is not a generated column,
-- because putting Markdown semantics in SQL would split the parser across two
-- languages and serat-index owns no knowledge of Markdown (§2.1).

-- ============================================================================
-- Indexes (architecture.md §4.4)
-- ============================================================================
-- Every index below is justified by a read path that exists. None of them is
-- chosen by the planner reliably without statistics; see the ANALYZE at the end.

-- Every typed query's outer scan (FR-STR-05). Partial, because an untyped note
-- is always valid and most of a real vault is untyped, so the NULLs are the bulk
-- of the index and nobody searches them.
--
-- Measured on a 20,000-note fixture, 500 of them typed (SQLite 3.50.4):
--   full index    ANALYZE says "20000 10000" — two distinct values, so the
--                 planner's estimate for type='project' is 10,000 rows.
--   partial index ANALYZE says "500 500", the truth, and the index holds 500
--                 entries instead of 20,000.
-- Both produce the same plan for type='project' and for type IS NOT NULL
-- (SEARCH ... USING COVERING INDEX ix_notes_type); the partial one gives the
-- planner an estimate that is not off by 20x, which is what §4.3 is about.
-- Cost accepted: GROUP BY type (a P2 validation view) becomes a scan plus a
-- temp b-tree rather than an ordered index walk. That is 20,000 rows, once.
CREATE INDEX ix_notes_type ON notes(type) WHERE type IS NOT NULL;

-- Listing assets, and separating notes from assets in every other scan. This is
-- the index the planner wrongly preferred over ix_notes_type before ANALYZE
-- existed (§4.3): kind='note' matches nearly every row, type='project' a slice.
CREATE INDEX ix_notes_kind ON notes(kind);
-- Link resolution matches a bare `[[wikilink]]` against this. Without it the
-- join is a full scan of notes per link and the rebuild does not finish inside
-- NFR-PRF-04's budget (F-312).
CREATE INDEX ix_notes_file_name ON notes(file_name_fold) WHERE file_name_fold IS NOT NULL;

-- The `n.path = links.dst_path` comparisons, on the folded column. notes.path's UNIQUE
-- index stays binary and keeps its own job. 20,000 entries, not the 217,000 links.
CREATE INDEX ix_notes_path_fold ON notes(path_fold);

-- The online-only files, in path order (FR-VLT-12; user_version 18): the count, and a
-- page of the list without a scan of notes or a sort. Partial, so a vault with every
-- file local has an empty index.
CREATE INDEX ix_notes_not_local ON notes(path) WHERE local = 0;
-- The same for the notes Serat could not read (#402; user_version 20): empty in a vault
-- where every note was read, and maintained only for those that were not.
CREATE INDEX ix_notes_unread ON notes(path) WHERE unread_reason IS NOT NULL;

-- R3's sidecar-to-asset join (architecture §4.5, FR-BIN-02): "which asset has this
-- note as its sidecar". At most one entry per asset (200 in the benchmark vault).
-- Declared with R3, the first reader of it, although the writer that fills
-- `sidecar_path` is written by task #17 (user_version 8): the rebuild fills it with
-- one UPDATE after the load, so the index is built once over ~200 rows, and without it
-- the join is a scan of `notes` per result row.
CREATE INDEX ix_notes_sidecar ON notes(sidecar_path) WHERE sidecar_path IS NOT NULL;

-- The pivot join, one lookup per referenced field key per row (ADR-0003).
-- on_task is carried because every pivot tests on_task = 0, so the lookup of the
-- governing row is answered from the index alone (ADR-0022 Amendment 4). val_text is
-- carried for the common untyped projection; fields.id rides along as the rowid, which
-- is the __fid anchor.
CREATE INDEX ix_fields_note_key ON fields(note_id, key, on_task, val_text);

-- Range and equality predicates on one field across the whole vault. Partial,
-- because only the rows whose value landed in that column can ever match, and a
-- vault of 20,000 notes has far more text fields than date fields.
--
-- NOTE FOR THE SQ LOWERING (grammar/lowering.md). SQLite's partial-index prover
-- was measured, not assumed, against these three indexes on 3.50.4. Every
-- predicate shape the lowering emits proves val_x IS NOT NULL on its own:
--     key=? AND val_text=?                 -> SEARCH ... ix_fields_key_text
--     key=? AND val_date<?                 -> SEARCH ... ix_fields_key_date
--     key=? AND val_date BETWEEN ? AND ?   -> SEARCH ... ix_fields_key_date
--     key=? AND val_date IN (?,?)          -> SEARCH ... ix_fields_key_date
--     key=? AND val_date LIKE '2026-03%'   -> SEARCH ... ix_fields_key_date
--     key=? AND val_num>?                  -> SEARCH ... ix_fields_key_num
-- so no redundant IS NOT NULL term is needed. The one shape that cannot use
-- them is a bare `key=?` with no predicate on the value — a projection-only
-- reference — which is a full scan of fields. The lowering must reach a
-- projected field through the pivot join on ix_fields_note_key(note_id, key),
-- never by selecting on key alone.
CREATE INDEX ix_fields_key_date ON fields(key, val_date) WHERE val_date IS NOT NULL;
CREATE INDEX ix_fields_key_num  ON fields(key, val_num)  WHERE val_num  IS NOT NULL;
CREATE INDEX ix_fields_key_text ON fields(key, val_text) WHERE val_text IS NOT NULL;

-- Rollups read src; the backlinks pane reads dst (FR-NAV-04). The dst index also holds
-- src_note (user_version 18, ADR-0022 Amendment 2), so the sources of a note's inbound
-- links are read from the index without visiting its `links` rows.
CREATE INDEX ix_links_src ON links(src_note);
CREATE INDEX ix_links_dst ON links(dst_note, src_note);

-- Each note's inline tags (user_version 19, ADR-0022 Amendment 5): a tag condition of SQ
-- seeks a note's tags here without visiting its other links. Led by the note, so that a
-- save touches the few pages its own tags lie on. Disjoint from ix_links_unresolved,
-- whose predicate excludes tags.
CREATE INDEX ix_links_tag ON links(src_note, dst_fold) WHERE kind = 'tag';

-- What the re-resolution pass reads (task #13): scoped by dst_fold when a note is
-- saved, so it can find every link that might now name it without a table scan, and
-- kept partial on the predicate the comment above CREATE TABLE links pins as the
-- correct one -- dst_note IS NULL AND kind <> 'tag' -- so a tag never enters it.
CREATE INDEX ix_links_unresolved ON links(dst_fold)
    WHERE dst_note IS NULL AND kind <> 'tag';

-- Every open-task query, and it is always ordered by due date. Partial on
-- done = 0, which is the only side anyone queries: a vault accumulates done
-- tasks forever and never reads them in bulk.
CREATE INDEX ix_tasks_open ON tasks(due, note_id) WHERE done = 0;

-- Foreign-key child columns (user_version 7, task #51; architecture §4.4 ruling on
-- #47). No query reads these. With foreign_keys = ON, deleting a note cascades to its
-- blocks and SQLite then looks up every child row of each deleted block; with no
-- index on the child column each lookup is a full scan (a 679-in-degree note's save
-- took 924 ms p95 against NFR-PRF-03's 50 ms). The two on nullable columns are
-- partial: `child = ?` implies IS NOT NULL, and a NULL child references nothing.
-- serat-index's writer drops and recreates all four around a bulk load, like
-- ix_links_unresolved, so a rebuild sorts them once instead of maintaining them.
-- ix_links_tag is dropped and recreated the same way.
-- The four fields indexes above (ix_fields_*) are dropped and recreated the same way.
CREATE INDEX ix_links_src_block ON links(src_block) WHERE src_block IS NOT NULL;
CREATE INDEX ix_fields_block ON fields(block_id) WHERE block_id IS NOT NULL;
CREATE INDEX ix_tasks_block ON tasks(block_id);
CREATE INDEX ix_tasks_note ON tasks(note_id);

-- ============================================================================
-- Full-text search (FR-NAV-02 for note bodies; FR-NAV-08 for extracted binary content)
-- ============================================================================
-- External content: the text lives once, in blocks. An external-content FTS5
-- table over blocks is what makes a phrase inside a PDF and a phrase inside a
-- note come out of the same search box with no second code path — an extracted
-- block is a block (§7). The note half is FR-NAV-02 (P1); the PDF half is
-- FR-NAV-08 (P2), which split from it at the owner's P1 ruling.
--
-- rowid = blocks.id, so a hit joins straight back to its note, byte range or
-- locator, which is what "a snippet and a precise location" in FR-NAV-02 (notes)
-- and FR-NAV-08 (binaries, FR-BIN-06's locator) means.
--
-- Not here on purpose: prefix='2 3'. Search-as-you-type (NFR-PRF-06) wants it and
-- it costs rebuild time and file size, both of which P0 is measuring. P1 adds it
-- with the NFR-PRF-04 and NFR-PRF-06 numbers side by side.
CREATE VIRTUAL TABLE blocks_fts USING fts5(
    text,
    content       = 'blocks',
    content_rowid = 'id',
    tokenize      = "unicode61 remove_diacritics 2"
);

-- The triggers that keep it in step. The delete path is the one that is usually
-- wrong and is verified: an external-content FTS5 table cannot see the old row,
-- so a delete command must replay the OLD text exactly as it was indexed. Get
-- this wrong and the index rots silently — no error, just missing hits.
--
-- A FULL REBUILD MUST NOT LOAD THROUGH THESE TRIGGERS. Measured: 26,000 blocks
-- took 2.1 s in one transaction and 6.8-10.3 s across several with the triggers
-- live, against 0.32 s when they were dropped and blocks_fts was built once with
-- the FTS5 'rebuild' command; the resulting search index is identical. The
-- rebuild sequence in serat-index is therefore:
--
--   1. run this file
--   2. SELECT sql FROM sqlite_master WHERE type='trigger' AND tbl_name='blocks'
--      -- keep the strings, then DROP the three triggers
--   3. bulk-load notes, blocks, fields, links, tasks in batched transactions
--   4. INSERT INTO blocks_fts(blocks_fts) VALUES('rebuild')
--   5. re-execute the strings from step 2
--   6. UPDATE index_meta ... state='ready'; ANALYZE; wal_checkpoint(TRUNCATE)
--
-- Step 2 reads the triggers out of the database rather than keeping a second
-- copy of this DDL anywhere, so what is restored is identical to what was
-- delivered by construction and not by a test that has to catch a stale copy.
--
-- The INCREMENTAL path keeps the triggers. One save is a dozen blocks, and at
-- 100 blocks per transaction the trigger path cost 15 ms — inside NFR-PRF-03.
--
-- These fire on cascaded deletes as well as direct ones — verified by running
-- it on SQLite 3.42.0 and 3.50.4 here and, per finding F-02, through rusqlite on
-- the 3.54.1 the application actually links (re-verified under #112), with foreign_keys = ON and recursive_triggers
-- left at its default of 0. That is what makes "delete the note, delete its
-- blocks, delete its search rows" one DELETE FROM notes, and it is the reason
-- foreign_keys = ON is not optional on any connection: with it off, the blocks
-- survive, the triggers never run, and the FTS index silently keeps hits for
-- text that no longer exists.
CREATE TRIGGER blocks_fts_ai AFTER INSERT ON blocks BEGIN
    INSERT INTO blocks_fts(rowid, text) VALUES (new.id, new.text);
END;

CREATE TRIGGER blocks_fts_ad AFTER DELETE ON blocks BEGIN
    INSERT INTO blocks_fts(blocks_fts, rowid, text) VALUES ('delete', old.id, old.text);
END;

CREATE TRIGGER blocks_fts_au AFTER UPDATE ON blocks BEGIN
    INSERT INTO blocks_fts(blocks_fts, rowid, text) VALUES ('delete', old.id, old.text);
    INSERT INTO blocks_fts(rowid, text) VALUES (new.id, new.text);
END;

-- ============================================================================
-- Seed
-- ============================================================================
-- state='building' until the first full rebuild commits. An index opened in this
-- state was interrupted mid-build and is discarded (§3.4, NFR-REL-02).
INSERT INTO index_meta (id, schema_version, state) VALUES (1, 2, 'building');

-- ============================================================================
-- ANALYZE (architecture.md §4.3)
-- ============================================================================
-- This one produces no statistics — the tables are empty — but it creates
-- sqlite_stat1, so the planner has somewhere to read from and every later
-- ANALYZE is a data change rather than a schema change.
--
-- The statistics that matter are collected by serat-index, which MUST re-run
-- ANALYZE after every full rebuild and after any batch touching more than 5% of
-- notes (§3.1 step 5). Without them the planner picks ix_notes_kind over
-- ix_notes_type and every typed query degrades into a full scan (§4.3).
ANALYZE;
